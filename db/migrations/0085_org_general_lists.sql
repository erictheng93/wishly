-- 公益清單：type='relief'、屬於組織、event_id 與 permit_id 皆為 NULL（spec 2026-11-29-org-general-wishlists-design）。
-- 本案之後 type='relief' 的意思是「組織清單」，event_id 有值才是救災據點。
-- 既有資料只有個人清單（五欄全 NULL）與救災據點（五欄齊全），兩條約束都成立，不需回填。
ALTER TABLE wishlists DROP CONSTRAINT wishlists_relief_site,
  ADD CONSTRAINT wishlists_relief_site CHECK (
    (type = 'relief') = (org_id IS NOT NULL AND site_address IS NOT NULL AND site_status IS NOT NULL)
    AND (type = 'relief' OR (org_id IS NULL AND event_id IS NULL AND permit_id IS NULL
                             AND site_address IS NULL AND site_status IS NULL))),
  -- 救災據點必有事件與許可；公益清單兩者皆無。也是「無許可不能開救災據點」的 DB 保證
  ADD CONSTRAINT wishlists_relief_event_permit CHECK ((event_id IS NULL) = (permit_id IS NULL));

-- 上線 trigger：許可檢查只在有 permit_id（救災據點）時做；組織 verified 的檢查對公益清單照樣生效
CREATE OR REPLACE FUNCTION wishlists_relief_publish() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF NEW.type = 'relief' AND NEW.status = 'active' AND NEW.site_status = 'active' THEN
    -- 只在上線（INSERT / 狀態變成 active / 由暫停 / 關閉恢復營運）或換許可 / 換組織時檢查；已上線的據點暫停、關閉、改其他欄位不受許可到期影響
    IF TG_OP = 'UPDATE' THEN
      IF NEW.status IS NOT DISTINCT FROM OLD.status AND NEW.site_status IS NOT DISTINCT FROM OLD.site_status
         AND NEW.permit_id IS NOT DISTINCT FROM OLD.permit_id AND NEW.org_id IS NOT DISTINCT FROM OLD.org_id THEN
        RETURN NEW;
      END IF;
    END IF;
    IF NOT EXISTS (SELECT 1 FROM organizations WHERE id = NEW.org_id AND verification_status = 'verified') THEN
      RAISE EXCEPTION '組織未通過審核' USING ERRCODE = 'check_violation';
    END IF;
    IF NEW.permit_id IS NOT NULL AND NOT EXISTS (SELECT 1 FROM org_permits WHERE id = NEW.permit_id AND org_id = NEW.org_id
                   AND status = 'approved' AND (now() AT TIME ZONE 'Asia/Taipei')::date BETWEEN valid_from AND valid_to) THEN
      RAISE EXCEPTION '許可未核准或已過期' USING ERRCODE = 'check_violation';
    END IF;
  END IF;
  RETURN NEW;
END $$;
