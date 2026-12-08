#!/usr/bin/env python3
"""Exercise scripts/vps/wishly-autodeploy.sh against a fake curl: no GHCR, Dokploy, or root needed."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

SCRIPT = Path(__file__).with_name("vps") / "wishly-autodeploy.sh"
SECRETS = {"GHCR_TOKEN": "ghp_secret_pat", "DOKPLOY_API_KEY": "dokploy_secret_key"}

# Fake curl: answers the three endpoints from env, records arguments and checks the expected header in memory.
FAKE_CURL = r'''#!/usr/bin/env python3
import json, os, sys
stdin = sys.stdin.read() if not sys.stdin.isatty() else ""
url = next(a for a in sys.argv[1:] if a.startswith("http"))
has_api_key = ("x-api-key: " + os.environ["EXPECT_API_KEY"]) in stdin.splitlines()
with open(os.environ["CURL_LOG"], "a") as log:
    log.write(json.dumps({"argv": sys.argv[1:], "has_api_key": has_api_key, "url": url}) + "\n")
if "/token" in url:
    print('{"token":"bearer-xyz"}')
elif "/manifests/latest" in url:
    print("HTTP/2 200\r\ndocker-content-digest: " + os.environ["FAKE_DIGEST"] + "\r\n\r")
elif url.endswith("/api/application.deploy"):
    sys.exit(int(os.environ.get("FAKE_DEPLOY_EXIT", "0")))
elif "/api/deployment.all" in url:
    print(os.environ.get("FAKE_DEPLOYMENTS", "[]"))
'''

# Fake docker：只答 healthy 容器查詢；FAKE_DOCKER_DIGEST 為空代表沒有健康容器，否則有一個在跑該 digest。
FAKE_DOCKER = r'''#!/usr/bin/env python3
import os, sys
with open(os.environ["DOCKER_LOG"], "a") as log:
    log.write(" ".join(sys.argv[1:]) + "\n")
d = os.environ["FAKE_DOCKER_DIGEST"]
if sys.argv[1] == "ps":
    print("c1" if d else "")
elif sys.argv[1] == "inspect":
    print("img1")
else:
    print("ghcr.io/erictheng93/wishly-api@" + d)
'''


class AutodeployTests(unittest.TestCase):
    def setUp(self):
        temp_dir = tempfile.TemporaryDirectory()
        self.addCleanup(temp_dir.cleanup)
        self.dir = Path(temp_dir.name)
        bin_dir = self.dir / "bin"
        bin_dir.mkdir()
        (bin_dir / "curl").write_text(FAKE_CURL)
        (bin_dir / "flock").write_text("#!/bin/sh\nexit 0\n")  # macOS 沒有 flock；鎖本身不在測試範圍
        (bin_dir / "docker").write_text(FAKE_DOCKER)
        for name in ("curl", "flock", "docker"):
            (bin_dir / name).chmod(0o755)
        env_file = self.dir / "autodeploy.env"
        # 機密只放設定檔，與正式環境相同（腳本以 source 讀入）；環境變數不提供，確保測到這條路徑。
        env_file.write_text(f"GHCR_USER=bot\nGHCR_TOKEN={SECRETS['GHCR_TOKEN']}\n"
                            f"DOKPLOY_API_KEY={SECRETS['DOKPLOY_API_KEY']}\nDOKPLOY_APP_ID=app-123\n")
        self.state = self.dir / "state"
        self.log = self.dir / "curl.log"
        base = {k: v for k, v in os.environ.items() if k not in SECRETS}
        self.env = dict(base, PATH=f"{bin_dir}:{os.environ['PATH']}", CURL_LOG=str(self.log),
                        DOCKER_LOG=str(self.dir / "docker.log"),
                        EXPECT_API_KEY=SECRETS["DOKPLOY_API_KEY"],  # 只給假 curl 比對用，腳本不讀
                        WISHLY_AUTODEPLOY_ENV=str(env_file), WISHLY_AUTODEPLOY_STATE=str(self.state))

    def run_once(self, digest, deploy_exit=0, status=None, created="2999-01-01T00:00:00.000Z", healthy=None):
        self.log.unlink(missing_ok=True)
        (self.dir / "docker.log").unlink(missing_ok=True)
        deployments = [] if status is None else [{"title": f"autodeploy {digest}", "status": status, "createdAt": created}]
        env = dict(self.env, FAKE_DIGEST=digest, FAKE_DEPLOY_EXIT=str(deploy_exit), FAKE_DEPLOYMENTS=json.dumps(deployments),
                   FAKE_DOCKER_DIGEST=digest if healthy is None else healthy)  # 預設：健康容器正在跑這個 digest
        result = subprocess.run(["bash", str(SCRIPT)], env=env, text=True, capture_output=True)
        calls = [json.loads(line) for line in self.log.read_text().splitlines()] if self.log.exists() else []
        return result, calls

    def deploys(self, calls):
        return [c for c in calls if c["url"].endswith("/api/application.deploy")]

    def recorded(self):
        return (self.state / "deployed-digest").read_text().strip()

    def test_first_run_records_without_deploying_then_deploys_only_on_change(self):
        result, calls = self.run_once("sha256:aaa")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.deploys(calls), [])
        self.assertEqual(self.recorded(), "sha256:aaa")

        result, calls = self.run_once("sha256:aaa")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.deploys(calls), [])

        result, calls = self.run_once("sha256:bbb")
        self.assertEqual(result.returncode, 0, result.stderr)
        [deploy] = self.deploys(calls)
        self.assertEqual(deploy["url"], "http://localhost:3000/api/application.deploy")
        self.assertTrue(deploy["has_api_key"])
        body = json.loads(deploy["argv"][deploy["argv"].index("-d") + 1])
        self.assertEqual(body["applicationId"], "app-123")
        self.assertEqual(self.recorded(), "sha256:aaa")  # 只請求部署，尚未確認 done
        self.assertTrue((self.state / "pending-digest").read_text().startswith("sha256:bbb "))

        result, calls = self.run_once("sha256:bbb")  # Dokploy 尚無紀錄、pending 還新：等待
        self.assertEqual(self.deploys(calls), [])
        result, calls = self.run_once("sha256:bbb", status="running")
        self.assertEqual(self.deploys(calls), [])
        self.assertEqual(self.recorded(), "sha256:aaa")
        result, calls = self.run_once("sha256:bbb", status="error")  # 失敗但距上次觸發未滿 10 分鐘：等待
        self.assertEqual(self.deploys(calls), [])
        (self.state / "pending-digest").write_text("sha256:bbb 0\n")  # 模擬已過 10 分鐘
        result, calls = self.run_once("sha256:bbb", status="error")
        self.assertEqual(len(self.deploys(calls)), 1)
        result, calls = self.run_once("sha256:bbb", status="done")
        self.assertEqual(self.deploys(calls), [])
        self.assertEqual(self.recorded(), "sha256:bbb")
        self.assertFalse((self.state / "pending-digest").exists())

    def test_done_without_healthy_container_is_not_recorded(self):
        self.run_once("sha256:aaa")
        self.run_once("sha256:bbb")  # 觸發部署，pending 為剛剛
        result, calls = self.run_once("sha256:bbb", status="done", healthy="sha256:aaa")  # 健康的是舊版（rollback）
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue((self.dir / "docker.log").exists())
        self.assertEqual(self.deploys(calls), [])
        self.assertEqual(self.recorded(), "sha256:aaa")
        result, calls = self.run_once("sha256:bbb", status="done", healthy="")  # 完全沒有健康容器
        self.assertEqual(self.deploys(calls), [])
        self.assertEqual(self.recorded(), "sha256:aaa")
        (self.state / "pending-digest").write_text("sha256:bbb 0\n")  # 模擬已過 10 分鐘
        result, calls = self.run_once("sha256:bbb", status="done", healthy="")
        self.assertEqual(len(self.deploys(calls)), 1)
        self.assertIn("沒有健康的容器", result.stderr)
        self.assertEqual(self.recorded(), "sha256:aaa")

    def test_done_with_healthy_container_is_recorded_after_docker_check(self):
        self.run_once("sha256:aaa")
        self.run_once("sha256:bbb")
        result, calls = self.run_once("sha256:bbb", status="done")
        self.assertEqual(self.recorded(), "sha256:bbb")
        self.assertIn("ps -q --filter health=healthy", (self.dir / "docker.log").read_text())

    def test_rollback_to_previously_deployed_digest_redeploys(self):
        # A → B → A：歷史上 A 的 done 不能當成這次已部署
        old = "2020-01-01T00:00:00.000Z"
        (self.state).mkdir()
        (self.state / "deployed-digest").write_text("sha256:bbb\n")
        result, calls = self.run_once("sha256:aaa", status="done", created=old)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(len(self.deploys(calls)), 1)
        self.assertEqual(self.recorded(), "sha256:bbb")
        result, calls = self.run_once("sha256:aaa", status="done", created=old)  # 新紀錄尚未出現：等待
        self.assertEqual(self.deploys(calls), [])
        self.assertEqual(self.recorded(), "sha256:bbb")
        result, calls = self.run_once("sha256:aaa", status="done")
        self.assertEqual(self.deploys(calls), [])
        self.assertEqual(self.recorded(), "sha256:aaa")

    def test_failed_deploy_is_retried_on_next_run(self):
        self.run_once("sha256:aaa")
        result, calls = self.run_once("sha256:bbb", deploy_exit=22)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(len(self.deploys(calls)), 1)
        self.assertEqual(self.recorded(), "sha256:aaa")
        self.assertFalse((self.state / "pending-digest").exists())
        result, calls = self.run_once("sha256:bbb")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(len(self.deploys(calls)), 1)

    def test_missing_digest_fails_without_touching_state(self):
        self.run_once("sha256:aaa")
        result, calls = self.run_once("")
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.deploys(calls), [])
        self.assertEqual(self.recorded(), "sha256:aaa")

    def test_secrets_never_appear_in_process_arguments(self):
        self.run_once("sha256:aaa")
        _, calls = self.run_once("sha256:bbb")
        self.assertTrue(calls)
        for call in calls:
            for secret in SECRETS.values():
                self.assertNotIn(secret, " ".join(call["argv"]))


if __name__ == "__main__":
    unittest.main()
