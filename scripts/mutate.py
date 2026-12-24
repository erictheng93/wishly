#!/usr/bin/env python3
"""Run a green test, one mutant, and the restored test. No dependencies beyond Python/cargo."""
import difflib
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import sys

ROOT = Path(__file__).resolve().parent.parent
API = "apps/api/src/"
CHECK_TEST = "crowdfunding_checks_reject_invalid_money_and_lifecycle_shapes"
QUANTITY_TEST = "quantities_cannot_be_negative_zero_or_oversold"
LEDGER_TEST = "wallet_and_ledger_enforce_nonnegative_balance_and_append_only"
CDN_TEST = "privacy_archive_and_moderation_send_cdn_purge"
# path, enclosing Rust function (None for SQL), exact old text, replacement, binary, test
CASES = {
    "notify-bundle-lease": (API + "notify.rs", "handle", "AND (n.lease_until IS NULL OR n.lease_until <= now() OR n.lease_id = $7)", "", "notify_foundation", "bundling_skips_rows_leased_by_another_worker"),
    "cdn-private": (API + "wishlists.rs", "update", "crate::cdn::purge_wishlists(vec![w.slug.trim().to_string()]);", "", "cdn_invalidation", CDN_TEST),
    "cdn-archive": (API + "wishlists.rs", "archive", "crate::cdn::purge_wishlists(vec![w.slug.trim().to_string()]);", "", "cdn_invalidation", CDN_TEST),
    "user-suspend-reports-open-only": (API + "admin.rs", "update_user", "WHERE reported_user_id = $1 AND status = 'open'", "WHERE reported_user_id = $1", "report_console", "suspending_user_actions_only_their_open_reports"),
    "org-reject-reports-open-only": (API + "org_admin.rs", "review", "WHERE reported_org_id = $1 AND status = 'open'", "WHERE reported_org_id = $1", "report_review", "org_reject_closes_only_open_reports_and_notifies"),
    "cdn-hidden": (API + "reports.rs", "moderate", "crate::cdn::purge_wishlists(vec![slug.clone()]);", "", "cdn_invalidation", CDN_TEST),
    "cdn-account-delete": (API + "account.rs", "delete_me", "crate::cdn::purge_wishlists(slugs);", "", "account_deletion", "account_delete_purges_public_lists_after_commit"),
    "cdn-org-revoke": (API + "org_admin.rs", "review", "crate::cdn::purge_wishlists(slugs.iter().map(|s| s.trim().to_string()).collect());", "", "org_review", "revoke_demotes_active_sites_and_purges"),
    "cdn-permit-expiry": (API + "relief_events.rs", "permit_expiry_tick", "crate::cdn::purge_wishlists(rows.into_iter().map(|r| r.0.trim().to_string()).collect());", "", "relief_public", "permit_expiry_pauses_sites_and_purges"),
    "cdn-permit-expiry-event": (API + "relief_events.rs", "permit_expiry_tick", "crate::cdn::purge_events(ev);", "", "relief_public", "permit_expiry_pauses_sites_and_purges"),
    "org-restore-for-update": (API + "org_admin.rs", "restore", "FROM organizations WHERE id = $1 FOR UPDATE", "FROM organizations WHERE id = $1", "org_restore", "concurrent_restores_apply_once"),
    "org-restore-paused-only": (API + "org_admin.rs", "restore", "WHERE w.org_id = $1 AND w.type = 'relief' AND w.revoke_paused_at IS NOT NULL", "WHERE w.org_id = $1 AND w.type = 'relief'", "org_restore", "restore_within_window"),
    "org-restore-window": (API + "org_admin.rs", "restore", "COALESCE(revoked_at > now() - interval '7 days', false)", "true", "org_restore", "restore_rejected_cases"),
    "org-review-expected-status": (API + "org_admin.rs", "review", ".is_some_and(|expected| expected != &status)", ".is_some_and(|_| false)", "org_review", "stale_pending_rejection_cannot_revoke_after_approval"),
    "permit-review-expected-status": (API + "org_admin.rs", "review_permit", ".is_some_and(|expected| expected != &status)", ".is_some_and(|_| false)", "org_review", "stale_pending_rejection_cannot_revoke_after_approval"),
    "org-review-for-update": (API + "org_admin.rs", "review", "FROM organizations WHERE id = $1 FOR UPDATE", "FROM organizations WHERE id = $1", "org_review", "concurrent_reviews_apply_once"),
    "cdn-close-due": (API + "wishlists.rs", "close_due", "crate::cdn::purge_wishlists(rows.iter().map(|r| r.1.trim().to_string()).collect());", "", "closes_at", "close_due_purges_due_public_lists_and_keeps_future_lists_cached"),
    "ledger-update": ("db/migrations/0004_crowdfund.sql", None, "BEFORE UPDATE OR DELETE ON point_ledger", "BEFORE DELETE ON point_ledger", "migration_constraints", LEDGER_TEST),
    "ledger-delete": ("db/migrations/0004_crowdfund.sql", None, "BEFORE UPDATE OR DELETE ON point_ledger", "BEFORE UPDATE ON point_ledger", "migration_constraints", LEDGER_TEST),
    "wallet-for-update": (API + "contributions.rs", "create", "SELECT status::text FROM point_wallets WHERE id = $1 FOR UPDATE", "SELECT status::text FROM point_wallets WHERE id = $1", "concurrency", "wallet_freeze_vs_pledge_checks_status_under_lock"),
    "reallocate-wallet-for-update": (API + "contributions.rs", "reallocate", "SELECT status::text FROM point_wallets w WHERE w.id = $1 FOR UPDATE", "SELECT status::text FROM point_wallets w WHERE w.id = $1", "concurrency", "wallet_freeze_vs_reallocate_checks_status_under_lock"),
    "claim-wishlist-for-share": (API + "claims.rs", "create", "FROM wishlists w WHERE w.id = $1 FOR SHARE\"", "FROM wishlists w WHERE w.id = $1\"", "concurrency", "archive_vs_waiting_claim_cannot_accept_after_archive_commit"),
    "absorb-skip-locked": (API + "identities.rs", "lock_blank", "SELECT id FROM users WHERE id=$1 FOR UPDATE SKIP LOCKED", "SELECT id FROM users WHERE id=$1 FOR UPDATE", "identities", "absorb_does_not_wait_for_a_locked_account"),
    "absorb-wallet-lock": (API + "identities.rs", "lock_blank", "SELECT id FROM point_wallets WHERE user_id=$1 FOR UPDATE SKIP LOCKED", "SELECT id FROM point_wallets WHERE user_id=$1", "identities", "absorb_is_busy_while_a_wallet_credit_is_in_flight"),
    "grant-recheck-after-wallet-lock": (API + "orders.rs", "grant", "if !live {", "if false {", "concurrency", "grant_waiting_on_wallet_rechecks_account_deleted_by_absorb"),
    "idempotency-claim-on-conflict": (API + "idempotency.rs", "begin", "ON CONFLICT (scope, key) DO NOTHING RETURNING key", "RETURNING key", "concurrency", "same_key_claim_requests_overlap_and_claim_once"),
    "idempotency-pledge-on-conflict": (API + "idempotency.rs", "begin", "ON CONFLICT (scope, key) DO NOTHING RETURNING key", "RETURNING key", "concurrency", "same_key_pledge_requests_overlap_and_debit_once"),
    "delete-item-for-update": (API + "wishlists.rs", "item_delete", "SELECT id FROM wishlist_items WHERE id=$1 FOR UPDATE", "SELECT id FROM wishlist_items WHERE id=$1", "concurrency", "force_delete_vs_claim_update_uses_item_then_claim_lock_order"),
    "item-delete-wishlist-lock": (API + "wishlists.rs", "item_delete", "SELECT id FROM wishlists WHERE id=$1 FOR NO KEY UPDATE", "SELECT id FROM wishlists WHERE id=$1 FOR UPDATE", "concurrency", "receipt_vs_item_delete_no_deadlock"),
    "item-delete-stale-funding-mode": (API + "wishlists.rs", "item_delete", "if pledged > 0 {", "if item.funding_mode == \"crowdfund\" && pledged > 0 {", "concurrency", "item_delete_sees_pledge_made_after_it_read_the_item"),
    "reallocation-source-first": (API + "contributions.rs", "reallocate", "ORDER BY id FOR UPDATE", "ORDER BY CASE WHEN id = $1 THEN 0 ELSE 1 END FOR UPDATE", "concurrency", "opposite_reallocations_lock_lowest_item_first_without_deadlock"),
    "reallocate-donor-lock": (API + "contributions.rs", "reallocate", "\"SELECT id FROM users WHERE id = $1 AND deleted_at IS NULL FOR SHARE\"", "\"SELECT id FROM users WHERE id = $1 AND deleted_at IS NULL\"", "concurrency", "account_delete_vs_reallocate_locks_donor_before_wallet"),
    "suspended-owner-lock": (API + "access.rs", "lock_owner", "FOR SHARE OF u", "", "concurrency", "claim_waits_on_owner_suspension"),
    "suspended-owner-increase-lock": (API + "claims.rs", "apply", "WHERE i.id = $1 FOR SHARE OF u", "WHERE i.id = $1", "concurrency", "claim_increase_waits_on_owner_suspension"),
    "event-merge-lock-order": (API + "relief_events.rs", "merge", "SELECT id, merged_into, moderation_status::text FROM relief_events WHERE id = ANY($1) ORDER BY id FOR UPDATE\")\n        .bind(vec![id, b.into])", "SELECT id, merged_into, moderation_status::text FROM relief_events WHERE id = $1 FOR UPDATE\")\n        .bind(id).fetch_all(&mut *tx).await?;\n    sqlx::query(\"SELECT pg_sleep(0.3)\").execute(&mut *tx).await?;\n    let rows = sqlx::query_as::<_, (Uuid, Option<Uuid>, String)>(\"SELECT id, merged_into, moderation_status::text FROM relief_events WHERE id = ANY($1) ORDER BY id FOR UPDATE\")\n        .bind(vec![id, b.into])", "relief_events", "concurrent_opposite_merges_no_deadlock"),
    "topup-for-update": (API + "topup.rs", "credit", "WHERE id = $1 FOR UPDATE", "WHERE id = $1", "topup", "webhook_blocked_on_row_lock_does_not_credit_twice"),
    "topup-query-skip": (API + "topup.rs", "confirm", "if !sig_ok || !paid {", "if false {", "topup", "query_confirm_mismatch_does_not_credit_and_is_retryable"),
    "topup-query-sig": (API + "topup.rs", "confirm", "let sig_ok = valid_mac(&q, cfg);", "let sig_ok = true;", "topup", "query_confirm_mismatch_does_not_credit_and_is_retryable"),
    "lot-debit-order": (API + "points.rs", "debit", "WHEN 'adjustment' THEN 2 ELSE 3 END", "WHEN 'adjustment' THEN 3 ELSE 2 END", "point_lots", "pledge_deducts_lots_in_order_splits_ledger_and_withdraw_restores_original_lots"),
    "lot-debit-allocations": (API + "points.rs", "debit", 'if e.kind == "pledge" {', 'if e.kind == "never" {', "point_lots", "pledge_deducts_lots_in_order_splits_ledger_and_withdraw_restores_original_lots"),
    "lot-return-order": (API + "points.rs", "return_to_allocations", "WHEN 'topup' THEN 0", "WHEN 'topup' THEN 4", "point_lots", "partial_refund_and_failed_release_return_to_original_lots_topup_first"),
    "lot-return-allocation-update": (API + "points.rs", "return_to_allocations", "SET refunded_points = refunded_points + $3", "SET refunded_points = refunded_points + 0 * $3", "point_lots", "partial_refund_and_failed_release_return_to_original_lots_topup_first"),
    "lot-reallocate-allocations": (API + "contributions.rs", "reallocate", "UPDATE contribution_lot_allocations SET contribution_id = $2 WHERE contribution_id = $1", "UPDATE contribution_lot_allocations SET contribution_id = contribution_id WHERE contribution_id = $1 AND $2::uuid IS NOT NULL", "point_lots", "reallocation_moves_allocations_so_release_still_returns_original_lots"),
    "lot-source-uk": ("db/migrations/0022_point_lots.sql", None, "CREATE UNIQUE INDEX point_lots_source_uk", "CREATE INDEX point_lots_source_uk", "point_lots", "topup_creates_cash_refundable_lot_and_duplicate_credit_is_blocked"),
    "lot-ledger-ref-uk": ("db/migrations/0022_point_lots.sql", None, "(wallet_id, entry_type, ref_type, ref_id, lot_id)", "(wallet_id, entry_type, ref_type, ref_id)", "point_lots", "ledger_ref_unique_is_per_lot"),
    "lot-balance-reconciliation": ("apps/api/tests/common/mod.rs", "assert_points_reconciled", "lot_sum_off.is_empty()", "true", "point_lots", "lot_balance_reconciliation_detects_drift"),
    "lot-ledger-reconciliation": ("apps/api/tests/common/mod.rs", "assert_points_reconciled", "lot_ledger_off.is_empty()", "true", "point_lots", "lot_ledger_reconciliation_detects_drift"),
    "allocation-reconciliation": ("apps/api/tests/common/mod.rs", "assert_points_reconciled", "alloc_off.is_empty()", "true", "point_lots", "allocation_reconciliation_detects_drift"),
    "cash-refund-refundable-only": (API + "points.rs", "cash_refund_debit", "WHERE wallet_id = $1 AND cash_refundable AND remaining_points > 0", "WHERE wallet_id = $1 AND remaining_points > 0", "wallet_ops", "cash_refund_takes_only_refundable_lots_and_is_idempotent"),
    "cash-refund-restore-lots": (API + "points.rs", "cash_refund_restore", "SET remaining_points = remaining_points + $2 WHERE id = $1", "SET remaining_points = remaining_points + 0 * $2 WHERE id = $1", "wallet_ops", "staff_processes_cash_refunds_and_rejection_restores_original_lots"),
    "cash-refund-state-guard": (API + "wallet_ops.rs", "cash_refund_patch", "ELSE status IN ('requested', 'processing') END", "ELSE true END", "wallet_ops", "staff_processes_cash_refunds_and_rejection_restores_original_lots"),
    "cash-refund-reject-once": (API + "wallet_ops.rs", "cash_refund_patch", "ELSE status IN ('requested', 'processing') END", "ELSE true END", "wallet_ops", "concurrent_rejections_restore_points_once"),
    "wallet-debt-state-guard": (API + "wallet_ops.rs", "debt_patch", "WHERE id = $1 AND status = 'open'", "WHERE id = $1", "wallet_ops", "charge_back_recovers_remaining_lot_records_debt_and_is_idempotent"),
    "debt-offset-settled-guard": (API + "points.rs", "offset_charged_back", "d.status IN ('open', 'written_off')", "true", "wallet_ops", "settled_debt_lets_returned_points_credit_normally"),
    "user-date-sent-on-conflict": (API + "user_dates.rs", "date_tick_at", "ON CONFLICT DO NOTHING RETURNING date_id", "RETURNING date_id", "user_dates", "idempotent_same_year"),
    "birthday-friend-once": (API + "birthday.rs", "birthday_tick_at", "VALUES ($1, $2) ON CONFLICT DO NOTHING RETURNING wishlist_id", "VALUES ($1, $2) ON CONFLICT (wishlist_id, year) DO UPDATE SET year = EXCLUDED.year RETURNING wishlist_id", "birthday_notify", "tick_recipients_and_idempotency"),
    "birthday-nudge-once": (API + "birthday.rs", "birthday_tick_at", "WHERE id = $1 AND birthday_nudged_year IS DISTINCT FROM $2 RETURNING id", "WHERE id = $1 RETURNING id", "birthday_notify", "nudge_rules"),
    "debt-offset-return-path": (API + "points.rs", "return_to_allocations", "running = offset_charged_back(tx, wallet_id, lot, take, running).await?;", "let _ = offset_charged_back;", "wallet_ops", "withdrawn_pledge_after_charge_back_offsets_debt_instead_of_reviving_points"),
    "charge-back-idempotent": (API + "wallet_ops.rs", "charge_back", 'if status != "paid" && status != "disputed" {', "if false {", "wallet_ops", "charge_back_recovers_remaining_lot_records_debt_and_is_idempotent"),
    "topup-dispute-row-lock": (API + "wallet_ops.rs", "lock_topup", "FROM topups WHERE id = $1 FOR UPDATE", "FROM topups WHERE id = $1", "wallet_ops", "concurrent_lost_waits_on_topup_row_lock_and_charges_back_once"),
    "topup-dispute-state-guard": (API + "wallet_ops.rs", "topup_dispute", "if !applied && !already {", "if false {", "wallet_ops", "staff_dispute_rejects_bad_state_input_and_non_staff"),
    "account-delete-topup-lock": (API + "account.rs", "delete_me", "WHERE w.user_id = $1 ORDER BY t.id FOR UPDATE OF t", "WHERE w.user_id = $1 ORDER BY t.id", "concurrency", "account_delete_waits_on_topup_lock_then_sees_dispute_freeze"),
    "account-delete-donor-wallets": (API + "account.rs", "delete_me", "OR id IN (SELECT", "AND id NOT IN (SELECT", "concurrency", "account_delete_locks_wallets_in_id_order"),
    "org-apply-for-update": (API + "orgs.rs", "lock", " FROM organizations WHERE id=$1 FOR UPDATE", " FROM organizations WHERE id=$1", "org_apply", "patch_waits_on_org_row_lock_then_sees_rejection"),
    "org-last-owner-for-update": (API + "org_members.rs", "lock_org", "FROM organizations WHERE id=$1 FOR UPDATE", "FROM organizations WHERE id=$1", "org_members", "concurrent_mutual_demotion_keeps_one_owner"),
    "relief-publish-org-lock": (API + "wishlists.rs", "relief_publishable", "FROM organizations WHERE id = $1 FOR SHARE", "FROM organizations WHERE id = $1", "org_sites", "publish_waits_on_org_lock_then_sees_revocation"),
    "event-unhide-org-lock": (API + "relief_events.rs", "moderate", "AND type = 'relief') ORDER BY id FOR SHARE", "AND type = 'relief') ORDER BY id", "relief_events", "unhide_waits_on_org_lock_then_sees_revocation"),
    "event-hide-org-lock": (API + "relief_events.rs", "moderate", "ORDER BY id FOR SHARE\")\n        .bind(id)", "ORDER BY id FOR SHARE\")\n        .bind(if hide { Uuid::nil() } else { id })", "concurrency", "event_hide_vs_permit_review_no_deadlock"),
    "event-merge-org-lock": (API + "relief_events.rs", "merge", "ORDER BY id FOR SHARE", "ORDER BY id", "concurrency", "event_merge_vs_permit_review_no_deadlock"),
    "site-event-lock": (API + "org_sites.rs", "lock_event", "FROM relief_events WHERE id = $1 FOR SHARE", "FROM relief_events WHERE id = $1", "org_sites", "create_waits_on_event_lock_then_sees_hidden"),
    "site-fields-org-lock": (API + "wishlists.rs", "apply_site_fields", "SELECT id FROM organizations WHERE id = $1 FOR SHARE", "SELECT id FROM organizations WHERE id = $1", "org_sites", "patching_event_waits_on_org_lock"),
    "user-suspend-org-lock": (API + "admin.rs", "update_user", "ORDER BY id FOR UPDATE\")\n            .bind(id).fetch_all", "ORDER BY id\")\n            .bind(id).fetch_all", "org_sites", "suspend_waits_on_org_lock_then_promotes"),
    "account-delete-org-lock": (API + "account.rs", "delete_me", "WHERE id = ANY($1) ORDER BY id FOR UPDATE", "WHERE id = ANY($1) ORDER BY id", "org_sites", "delete_me_waits_on_org_lock"),
    "relief-resume-permit-check": (API + "wishlists.rs", "update", "(w.permit_id != old_permit || resumed)", "w.permit_id != old_permit", "org_sites", "resume_rechecks_permit_and_org"),
    "site-status-stale-guard": (API + "wishlists.rs", "update", "AND site_status IS NOT DISTINCT FROM $22 AND event_id IS NOT DISTINCT FROM $23", "AND ($22::text IS NULL OR true) AND ($23::uuid IS NULL OR true)", "org_sites", "patch_overwriting_concurrent_site_status_or_event_is_409"),
    "site-manage-org-branch": (API + "wishlists.rs", None, "can_manage_wishlist(owner_id, org_id, $2)", "owner_id=$2", "org_sites", "other_coordinator_can_edit_site"),
    "update-status-stale": (API + "wishlists.rs", "update", "AND status=$14::wishlist_status", "AND $14::text IS NOT NULL", "concurrency", "patch_wishlist_with_stale_status_returns_409"),
    "block-request-pair-lock": (API + "friends.rs", "request", "lock_pair(&mut tx, u.id, t).await?;", "", "blocks", "request_waits_on_pair_lock_then_sees_block"),
    "block-accept-pair-lock": (API + "friends.rs", "accept", "lock_pair(&mut tx, u.id, peer).await?;", "", "blocks", "accept_waits_on_pair_lock_then_sees_block"),
    "block-invite-pair-lock": (API + "friends.rs", "invite_accept", "lock_pair(&mut tx, u.id, inviter).await?;", "", "blocks", "invite_accept_waits_on_pair_lock_then_sees_block"),
    "recovery-regen-user-lock": (API + "security.rs", "new_recovery_codes", "SELECT 1 FROM users WHERE id=$1 FOR UPDATE", "SELECT 1 FROM users WHERE id=$1", "mfa_sessions", "regenerate_recovery_waits_on_user_row_lock"),
    "archive-status-for-update": (API + "wishlists.rs", "archive", "WHERE id=$1 AND status<>'archived' FOR NO KEY UPDATE)", "WHERE id=$1 AND status<>'archived')", "concurrency", "archive_vs_concurrent_close_does_not_grace_twice"),
    "archive-wishlist-lock": (API + "wishlists.rs", "archive", "status<>'archived' FOR NO KEY UPDATE)", "status<>'archived' FOR UPDATE)", "concurrency", "receipt_vs_archive_no_deadlock"),
    "account-delete-site-lock": (API + "account.rs", "delete_me", "ORDER BY id FOR NO KEY UPDATE)", "ORDER BY id FOR UPDATE)", "concurrency", "receipt_vs_account_delete_no_deadlock"),
    "account-delete-closed-site-lock": (API + "account.rs", "delete_me", "ORDER BY w.id FOR NO KEY UPDATE OF w)", "ORDER BY w.id FOR UPDATE OF w)", "concurrency", "receipt_vs_account_delete_no_deadlock"),
    "claim-lock-timeout": (API + "claims.rs", "create", "crate::begin_contended(&st.pool).await?", "st.pool.begin().await?", "db_overload", "claim_waiting_on_hot_item_gives_up_with_503"),
    "login-reserve-lock": (API + "auth_ext.rs", "login", "SELECT pg_advisory_xact_lock(hashtext($1), hashtext($2))", "SELECT hashtext($1), hashtext($2)", "login_accounting", "reservation_lock_serializes_count_and_insert"),
    "login-count-reservations": (API + "auth_ext.rs", "login_failure_counts", "(pending_until IS NULL OR pending_until > now())", "pending_until IS NULL", "login_accounting", "concurrent_last_ip_slot_admits_only_one_bad_password"),
    "login-recheck-password-hash": (API + "auth.rs", "new_session", "if !same {", "if false {", "concurrency", "password_login_rechecks_hash_after_concurrent_reset"),
    "change-password-user-lock": (API + "security.rs", "change_password", "SELECT id FROM users WHERE id=$1 FOR UPDATE", "SELECT id FROM users WHERE id=$1", "concurrency", "change_password_serializes_on_the_users_row"),
    "receipt-item-key-share": (API + "org_receipts.rs", "record", " FOR KEY SHARE OF i", "", "relief_receipts", "linked_receipt_locks_item_before_claim"),
    "receipt-claim-for-share": (API + "org_receipts.rs", "record", " FOR SHARE OF c", "", "relief_receipts", "linked_receipt_waits_on_claim_lock_then_sees_cancel"),
    "receipt-claim-on-conflict": (API + "org_receipts.rs", "record", "ON CONFLICT (claim_id) WHERE claim_id IS NOT NULL AND voided_at IS NULL DO NOTHING ", "", "relief_receipts", "linked_receipt_notifies_only_its_donor_and_can_be_corrected"),
    "thank-you-claim-lock": (API + "claims.rs", "thank_you", " FOR UPDATE OF c", "", "owner_claim_actions", "thank_you_waits_on_claim_lock_and_never_overwrites"),
    "wishlist-delete-archived-only": (API + "wishlists.rs", "delete_permanent", "WHERE id = $1 AND status IN ('archived', 'draft') AND deleted_at IS NULL FOR UPDATE", "WHERE id = $1 AND deleted_at IS NULL FOR UPDATE", "wishlist_delete", "permanent_delete_requires_archived"),
    "wishlist-delete-active-claims": (API + "wishlists.rs", "delete_permanent", "c.status IN ('reserved', 'purchased')", "c.status IN ('reserved')", "wishlist_delete", "active_claims_block_delete_until_finished"),
    "wishlist-delete-active-orders": (API + "wishlists.rs", "delete_permanent", "AND (i.funding_status = 'funded'", "AND (false", "wishlist_delete", "active_purchase_blocks_delete_until_delivered"),
    "address-put-list-lock": (API + "wishlists.rs", "address_put", "WHERE id = $1 FOR SHARE", "WHERE id = $1", "wishlist_delete", "address_and_invite_writers_wait_for_list_lock_then_404"),
    "address-default-list-lock": (API + "wishlists.rs", "address_from_default", "WHERE id = $1 FOR SHARE", "WHERE id = $1", "wishlist_delete", "address_and_invite_writers_wait_for_list_lock_then_404"),
    "invite-list-lock": (API + "friends.rs", "invite_create", "AND deleted_at IS NULL FOR SHARE", "AND deleted_at IS NULL", "wishlist_delete", "address_and_invite_writers_wait_for_list_lock_then_404"),
    "login-cleared-filter": (API + "auth_ext.rs", "login_failure_counts", "AND cleared_at IS NULL AND", "AND", "account_security", "login_success_clears_lockout_but_keeps_failures_for_analytics"),
    "login-reserve-commits-before-argon": (API + "auth_ext.rs", "login", "        tx.commit().await?;\n        fid\n", "        std::mem::forget(tx);\n        fid\n", "lib", "auth_ext::argon_tests::login_holds_no_db_connection_while_waiting_for_argon"),
    "media-key-lock": (API + "uploads.rs", "lock_key", "SELECT pg_advisory_xact_lock($1, hashtext($2))", "SELECT $1::int, hashtext($2)", "lib", "uploads::tests::retire_waits_for_in_flight_attachment"),
    "media-user-lock": (API + "uploads.rs", "lock_user", "SELECT pg_advisory_xact_lock($1, hashtext($2))", "SELECT $1::int, hashtext($2)", "account_media_cleanup", "delete_me_removes_unshared_media_only"),
    "user-links-advisory-lock": (API + "user_links.rs", "replace", "crate::uploads::media_tx(&st.pool, u.id).await?", "st.pool.begin().await?", "user_links", "concurrent_puts_keep_limit"),
    "otp-cooldown-lock": (API + "ratelimit.rs", "cooldown", "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))", "SELECT hashtextextended($1, 0)", "ratelimit", "cooldown_waits_on_key_lock_then_sees_committed_hit"),
    "close-friends-owner-lock": (API + "close_friends.rs", "insert_capped", "SELECT pg_advisory_xact_lock(hashtextextended('close_friends:' || $1::text, 0))", "SELECT hashtextextended('close_friends:' || $1::text, 0)", "close_friends", "concurrent_adds_respect_limit"),
    "media-remember-on-conflict": (API + "uploads.rs", None, "INSERT INTO user_media (user_id, object_key) VALUES ($1,$2) ON CONFLICT DO NOTHING", "INSERT INTO user_media (user_id, object_key) VALUES ($1,$2)", "lib", "uploads::tests::remember_media_is_idempotent"),
    "media-retire-request-lock": (API + "uploads.rs", "request_retire", "        lock_key(tx, key).await?;\n", "        let _ = key;\n", "lib", "uploads::tests::retire_request_survives_concurrent_drain"),
    "media-purge-rotation": (API + "uploads.rs", "drain_media", "ORDER BY max(purge_tried_at) NULLS FIRST, object_key", "ORDER BY object_key", "media_purge_rotation", "failing_keys_do_not_starve_the_purge_queue"),
    "media-publish-recheck": (API + "uploads.rs", "publish_checked", "if is_retired(&pool, &key).await? {", "if false {", "account_media_cleanup", "delete_me_removes_unshared_media_only"),
    "media-publish-fence": (API + "uploads.rs", "publish_checked", "SET publishing_until=greatest(publishing_until, now() + interval '10 minutes')", "SET publishing_until=publishing_until", "media_publish_fencing", "late_origin_writes_cannot_restore_deleted_images"),
    "media-purge-fence": (API + "uploads.rs", "drain_media", "\n                 AND NOT EXISTS (SELECT 1 FROM user_media f WHERE f.object_key=$1 AND f.publishing_until >= $2)", "", "media_publish_crash", "purge_waits_for_publish_fence_left_by_a_crash"),
    "claim-patch-lock-timeout": (API + "claims.rs", "apply", "crate::begin_contended(&st.pool).await?", "st.pool.begin().await?", "db_overload", "claim_status_change_waiting_on_hot_item_gives_up_with_503"),
    "pledge-lock-timeout": (API + "contributions.rs", "create", "crate::begin_contended(&st.pool).await?", "st.pool.begin().await?", "db_overload", "pledge_waiting_on_hot_item_gives_up_with_503"),
    "notifications-user-fk": ("db/migrations/0050_notification_center.sql", None, "ALTER TABLE notifications DROP CONSTRAINT notifications_user_id_fkey;", "", "concurrency", "account_delete_waits_on_topup_lock_then_sees_dispute_freeze"),
    "push-endpoint-reassign": (API + "push.rs", "subscribe", "DO UPDATE SET user_id = EXCLUDED.user_id,", "DO UPDATE SET user_id = push_subscriptions.user_id,", "push", "subscribe_upserts_reassigns_and_delete_is_own_only"),
    "activity-on-conflict": (API + "session.rs", None, "ON CONFLICT DO NOTHING", "", "activity_days", "stale_session_with_existing_row_still_advances_last_seen"),
    "activity-not-exists": (API + "session.rs", None, " OR NOT EXISTS (SELECT 1 FROM user_activity_days a WHERE a.user_id = u.id AND a.day = (now() AT TIME ZONE 'Asia/Taipei')::date)", "", "activity_days", "fresh_session_but_missing_today_row_reinserts"),
    "invite-list-allowed-on-conflict": (API + "close_friends.rs", "insert_capped", "VALUES ($1, $2) ON CONFLICT DO NOTHING", "VALUES ($1, $2)", "friend_invite_wishlist", "selected_list_invite_adds_accepter_even_if_already_friends"),
    "invite-list-selected-only": (API + "friends.rs", "invite_accept", 'if vis == "selected" {', "if false {", "friend_invite_wishlist", "selected_list_invite_adds_accepter_even_if_already_friends"),
    "close-friends-owner-scope": (API + "access.rs", "check_wishlist", "c.owner_id = $1 AND", "c.owner_id = $1 OR", "close_friends", "selected_list_visible_to_close_only"),
    "support-message-lock": (API + "support_thread.rs", "add", "FROM support_requests WHERE id=$1 FOR UPDATE", "FROM support_requests WHERE id=$1", "support_requests", "concurrent_followups_respect_file_and_message_limits"),
    "support-assign-lock": (API + "support_thread.rs", "assign", "FROM support_requests WHERE id=$1 FOR UPDATE", "FROM support_requests WHERE id=$1", "support_requests", "assignment_waits_on_ticket_lock_then_sees_close"),
    "support-proof-single-use": (API + "support_guest.rs", "exchange", "SET guest_proof_hash = NULL, guest_proof_until = NULL,\n            guest_session_hash", "SET guest_session_hash", "support_guest", "email_proof_and_session_are_scoped_and_expire"),
    "support-proof-hash": (API + "support_guest.rs", "exchange", " AND guest_proof_hash = $2 AND", " AND $2::bytea IS NOT NULL AND", "support_guest", "email_proof_and_session_are_scoped_and_expire"),
    "support-proof-expiry": (API + "support_guest.rs", "exchange", " AND guest_proof_until > now()", "", "support_guest", "email_proof_and_session_are_scoped_and_expire"),
    "support-session-expiry": (API + "support_guest.rs", "authorize", " AND guest_session_until > now())", ")", "support_guest", "email_proof_and_session_are_scoped_and_expire"),
    "close-friends-unfriend-cleanup": (API + "friends.rs", "unfriend", "DELETE FROM close_friends WHERE (owner_id = $1 AND friend_id = $2) OR (owner_id = $2 AND friend_id = $1)", "DELETE FROM close_friends WHERE owner_id = $1 AND friend_id = $2 AND false", "close_friends", "unfriend_removes_close_both_ways"),
    "unfriend-pair-lock": (API + "friends.rs", "unfriend", "lock_pair(&mut tx, u.id, other).await?;", "", "close_friends", "unfriend_waits_on_pair_lock"),
}
# Disable exactly one named constraint while retaining valid migration SQL.
for name, migration, constraint, test in [
    ("check-qty-needed", "0001_mvp.sql", "items_qty_needed_pos", QUANTITY_TEST),
    ("check-qty-range", "0001_mvp.sql", "items_qty_claimed_range", QUANTITY_TEST),
    ("check-wallet-balance", "0004_crowdfund.sql", "point_wallets_balance_nonneg", LEDGER_TEST),
    ("check-pledged-nonnegative", "0004_crowdfund.sql", "items_points_nonneg", CHECK_TEST),
    ("check-pledged-cap", "0004_crowdfund.sql", "items_pledged_le_target", CHECK_TEST),
    ("check-crowdfund-shape", "0004_crowdfund.sql", "items_crowdfund_shape", CHECK_TEST),
    ("check-funded-full", "0004_crowdfund.sql", "items_funded_is_full", CHECK_TEST),
    ("check-expired-time", "0004_crowdfund.sql", "items_expired_has_time", CHECK_TEST),
    ("check-crowdfund-no-claims", "0004_crowdfund.sql", "items_crowdfund_no_claims", CHECK_TEST),
    ("check-concierge-only", "0004_crowdfund.sql", "items_concierge_only", CHECK_TEST),
]:
    CASES[name] = ("db/migrations/" + migration, None, constraint, None, "migration_constraints", test)
CASES["check-relief-site"] = ("db/migrations/0085_org_general_lists.sql", None, "wishlists_relief_site", None, "org_schema", "relief_site_requires_org_event_permit_address_status")
CASES["check-relief-event-permit"] = ("db/migrations/0085_org_general_lists.sql", None, "wishlists_relief_event_permit", None, "org_schema", "relief_event_and_permit_are_paired")
CASES["org-restore-general-list"] = (API + "org_admin.rs", "restore", "WHEN w.permit_id IS NOT NULL AND NOT EXISTS (SELECT 1 FROM org_permits p", "WHEN NOT EXISTS (SELECT 1 FROM org_permits p", "org_restore", "restore_brings_back_general_list")
for name, function, condition in [
    ("claims-reconciliation", "assert_claims_reconciled", "drift.is_empty()"),
    ("wallet-reconciliation", "assert_points_reconciled", "bad.is_empty()"),
    ("contribution-reconciliation", "assert_points_reconciled", "drift.is_empty()"),
]:
    CASES[name] = ("apps/api/tests/common/mod.rs", function, condition, "true", "test_helpers", "fixtures_preserve_options_quantities_and_reconcile_domain_state")


FAILURE_MARKERS = {name: "CDN purge missing for wishlist" for name in CASES if name.startswith("cdn-")}
FAILURE_MARKERS.update({
    "user-suspend-reports-open-only": "已駁回的檢舉不可被停權覆寫",
    "org-reject-reports-open-only": "已駁回的檢舉不可被撤銷組織覆寫",
    "user-date-sent-on-conflict": "同年重跑不可重複排入",
    "absorb-skip-locked": "不可等待對方的列鎖",
    "absorb-wallet-lock": "入帳進行中不可併入",
    "grant-recheck-after-wallet-lock": "已刪帳號不可被入點",
    "ledger-update": "DB must reject SQLSTATE 23001 constraint unnamed",
    "ledger-delete": "DB must reject SQLSTATE 23001 constraint unnamed",
    "event-merge-lock-order": "opposite event merges caused a PostgreSQL deadlock: pg_stat_database.deadlocks",
    "wallet-for-update": "frozen wallet was debited by the racing pledge",
    "reallocate-wallet-for-update": 'expected 1 blocked statements containing "FROM point_wallets w WHERE w.id"',
    "claim-wishlist-for-share": "claim accepted after archive committed",
    "idempotency-claim-on-conflict": "claim idempotency ON CONFLICT missing: SQLSTATE 23505 constraint idempotency_keys_pkey",
    "idempotency-pledge-on-conflict": "pledge idempotency ON CONFLICT missing: SQLSTATE 23505 constraint idempotency_keys_pkey",
    "delete-item-for-update": "item deletion without item lock caused a PostgreSQL deadlock: pg_stat_database.deadlocks",
    "reallocation-source-first": "reallocation source-first lock order caused a PostgreSQL deadlock: pg_stat_database.deadlocks",
    "org-restore-for-update": "expected 2 restore statements blocked on the org row lock",
    "org-restore-paused-only": "left: Array [String(",
    "org-restore-general-list": "公益清單恢復後應回到上線",
    "org-restore-window": "RESTORE_NOT_ALLOWED",
    "org-review-expected-status": "INVALID_STATE",
    "permit-review-expected-status": "INVALID_STATE",
    "org-review-for-update": "expected 2 review statements blocked on the org row lock",
    "topup-for-update": "webhook credited twice or failed after concurrent credit",
    "topup-query-skip": "二次確認被略過：未付款 TradeStatus=0",
    "topup-query-sig": "二次確認被略過：回應簽章錯誤",
    "topup-dispute-row-lock": "charge_back applied twice",
    "topup-dispute-state-guard": "pending 不可",
    "account-delete-topup-lock": "FROM topups t JOIN point_wallets",
    "account-delete-donor-wallets": "等較小 id 的錢包時不可已持有本人錢包",
    "otp-cooldown-lock": "timed out waiting for DB operations blocked by fixture transaction",
    "close-friends-owner-lock": "concurrent adds exceeded the close-friends limit",
    "user-links-advisory-lock": "concurrent PUTs exceeded the link limit",
    "block-request-pair-lock": "timed out waiting for DB operations blocked by fixture transaction",
    "block-accept-pair-lock": "timed out waiting for DB operations blocked by fixture transaction",
    "block-invite-pair-lock": "timed out waiting for DB operations blocked by fixture transaction",
    "recovery-regen-user-lock": "timed out waiting for DB operations blocked by fixture transaction",
    "archive-status-for-update": "claim.list_closed sent more than once",
    "org-apply-for-update": "owner PATCH overwrote the concurrent rejection",
    "org-last-owner-for-update": "兩個 PATCH 都卡在組織列鎖",
    "relief-publish-org-lock": "timed out waiting for DB operations blocked by fixture transaction",
    "event-unhide-org-lock": "restored a site of a concurrently revoked org",
    "site-event-lock": "site created under a concurrently hidden event",
    "site-fields-org-lock": "timed out waiting for DB operations blocked by fixture transaction",
    "user-suspend-org-lock": "timed out waiting for DB operations blocked by fixture transaction",
    "account-delete-org-lock": "timed out waiting for DB operations blocked by fixture transaction",
    "site-manage-org-branch": "org coordinator lost site access",
    "relief-resume-permit-check": "resume ignored the revoked permit",
    "site-status-stale-guard": "PATCH overwrote a concurrent",
    "update-status-stale": "STALE_VERSION",
    "claim-lock-timeout": "請求一直卡在等鎖：交易沒有設 lock_timeout",
    "login-reserve-lock": "預約時計數與寫入須在同一把鎖內",
    "login-count-reservations": "最後一個 IP 名額只能放行一個密碼錯誤",
    "login-recheck-password-hash": "舊密碼不可在重設後建立 session",
    "change-password-user-lock": 'expected 1 blocked statements containing "SELECT id FROM users WHERE id=$1 FOR UPDATE"',
    "login-cleared-filter": "已清除的失敗不可再計入鎖定",
    "receipt-item-key-share": "實收登記在等品項鎖時已鎖住認領",
    "receipt-claim-for-share": "timed out waiting for DB operations blocked by fixture transaction",
    "receipt-claim-on-conflict": "同一認領不可重複登記實收",
    "thank-you-claim-lock": "謝卡不可被並行請求覆寫",
    "wishlist-delete-archived-only": "非封存清單不可永久刪除",
    "wishlist-delete-active-claims": "進行中的認領須擋下刪除",
    "wishlist-delete-active-orders": "進行中的採購須擋下刪除",
    "address-put-list-lock": "不可寫回已刪除的清單",
    "address-default-list-lock": "不可寫回已刪除的清單",
    "invite-list-lock": "不可寫回已刪除的清單",
    "login-reserve-commits-before-argon": "登入應先提交預約再等待 Argon2",
    "media-key-lock": "引用中的圖片不可退役",
    "media-user-lock": "requests should wait for the media lock",
    "media-remember-on-conflict": "重複記錄同一張圖片須冪等",
    "media-publish-recheck": "發佈後複查須補刪已退役圖片",
    "media-publish-fence": "寫 origin 前須先記下發佈圍欄",
    "media-purge-fence": "圍欄未過期不可標記已刪",
    "media-retire-request-lock": "退役要求不可遺失",
    "media-purge-rotation": "失敗的 key 不可一直卡住後面的待辦",
    "claim-patch-lock-timeout": "請求一直卡在等鎖：交易沒有設 lock_timeout",
    "pledge-lock-timeout": "請求一直卡在等鎖：交易沒有設 lock_timeout",
    "notifications-user-fk": "帳號刪除不可與爭議交易死鎖",
    "push-endpoint-reassign": "push endpoint not reassigned to the new user",
    "activity-on-conflict": "ON CONFLICT DO NOTHING missing: last_seen_at not advanced",
    "invite-list-allowed-on-conflict": "repeat accept must stay idempotent",
    "invite-list-selected-only": "accepter must be a close friend",
    "close-friends-owner-scope": "selected list must only open for the owner's own close friends",
    "close-friends-unfriend-cleanup": "unfriend must clear close_friends both ways",
    "unfriend-pair-lock": "timed out waiting for DB operations blocked by fixture transaction",
    "activity-not-exists": "NOT EXISTS clause missing: today's row not re-inserted",
    "lot-debit-order": "扣點順序必須是 bonus",
    "lot-debit-allocations": "pledge 必須寫入 allocations",
    "lot-return-order": "差額退回必須先回補可退現金的 topup 批次",
    "lot-return-allocation-update": "point_lots_remaining_range",
    "lot-reallocate-allocations": "分配必須跟著新認捐",
    "lot-source-uk": "point_lots_source_uk must reject a second topup lot",
    "lot-ledger-ref-uk": "point_ledger_ref_uk must allow one pledge split across lots",
    "lot-balance-reconciliation": "lot reconciliation accepted a drifted balance",
    "lot-ledger-reconciliation": "lot reconciliation accepted a drifted lot",
    "allocation-reconciliation": "allocation reconciliation accepted a drift",
    "cash-refund-refundable-only": "現金退款只能扣 cash_refundable 批次",
    "cash-refund-restore-lots": "rejected 必須依 lot_allocations 退回原批次",
    "cash-refund-state-guard": "cash refund state guard",
    "cash-refund-reject-once": "cash refund reject must restore exactly once",
    "wallet-debt-state-guard": "wallet debt state guard",
    "debt-offset-settled-guard": "settled debt must not offset returned points",
    "birthday-friend-once": "birthday friend notification queued twice",
    "birthday-nudge-once": "birthday nudge queued twice",
    "debt-offset-return-path": "returned points must offset the charge-back debt",
    "charge-back-idempotent": "charge_back must be idempotent",
    "support-message-lock": "並行追問不可超過附件上限",
    "support-assign-lock": "已結案的工單不可再指派",
    "support-proof-single-use": "驗證連結只能使用一次",
    "support-proof-hash": "錯誤的驗證碼不可換到工作階段",
    "support-proof-expiry": "過期的驗證連結不可使用",
    "support-session-expiry": "過期的工作階段不可使用",
    "notify-bundle-lease": "別人租約中的列不可被合併",
    "item-delete-wishlist-lock": "item delete vs receipt deadlocked",
    "item-delete-stale-funding-mode": "有贊助的品項不可無聲刪除",
    "archive-wishlist-lock": "archive vs receipt deadlocked",
    "account-delete-site-lock": "account delete vs receipt deadlocked",
    "account-delete-closed-site-lock": "account delete vs receipt deadlocked",
    "reallocate-donor-lock": "reallocate without donor lock deadlocked with account delete",
    "suspended-owner-lock": "停權中的清單不可認捐",
    "suspended-owner-increase-lock": "停權中的清單不可認捐",
    "event-hide-org-lock": "event hide vs permit review deadlocked",
    "event-merge-org-lock": "event merge vs permit review deadlocked",
    "claims-reconciliation": "claims reconciliation accepted a drifted cache",
    "wallet-reconciliation": "wallet reconciliation accepted a drifted balance",
    "contribution-reconciliation": "contribution reconciliation accepted a drifted cache",
})
for name, (_, _, constraint, replacement, _, _) in CASES.items():
    if replacement is None:
        FAILURE_MARKERS[name] = f"DB must reject SQLSTATE 23514 constraint {constraint}"
INFRA_FAILURES = (
    "INTERNAL_ERROR", "error: could not compile", "Connection refused", "connection refused",
    "pool timed out", "PoolTimedOut", "TooManyConnections", "remaining connection slots",
    "failed to initialize test database", "failed to acquire a connection",
)


def mutate(source, function, old, new):
    start, end = 0, len(source)
    if function:
        functions = list(re.finditer(r"^(?:pub(?:\(crate\))? )?(?:async )?fn (\w+)\b", source, re.M))
        matches = [i for i, match in enumerate(functions) if match[1] == function]
        if len(matches) != 1:
            raise ValueError(f"expected one function {function}, found {len(matches)}")
        index = matches[0]
        start = functions[index].start()
        end = functions[index + 1].start() if index + 1 < len(functions) else len(source)
    segment = source[start:end]
    if new is None:
        matches = list(re.finditer(r"\bCONSTRAINT\s+" + re.escape(old) + r"\s+CHECK\s*\(", segment))
        if len(matches) != 1:
            raise ValueError(f"expected one CHECK {old}, found {len(matches)}")
        opening = matches[0].end() - 1
        closing, depth = opening, 1
        while depth:
            closing += 1
            depth += (segment[closing] == "(") - (segment[closing] == ")")
        segment = segment[:opening] + "(true)" + segment[closing + 1:]
    else:
        if segment.count(old) != 1:
            raise ValueError(f"expected exactly one mutation anchor: {old}")
        segment = segment.replace(old, new, 1)
    return source[:start] + segment + source[end:]


def run(name, output):
    relative, function, old, new, binary, test = CASES[name]
    path = ROOT / relative
    directory = output / name
    directory.mkdir(parents=True, exist_ok=True)
    # A second interrupted run must never inherit a previous completed receipt.
    for artifact in ("baseline.log", "mutant.log", "restored.log", "mutant.patch", "result.json"):
        (directory / artifact).unlink(missing_ok=True)
    target = ["--lib"] if binary == "lib" else ["--test", binary]  # "lib": src 內的單元測試，test 寫完整模組路徑
    command = ["cargo", "test", "--manifest-path", "apps/api/Cargo.toml", "--locked", *target, test, "--", "--exact", "--nocapture"]
    result = {"mutation": name, "path": relative, "binary": binary, "test": test, "command": command,
              "result": "running", "phase": "preparing", "expected_failure_marker": FAILURE_MARKERS[name]}
    original, applied = None, False

    def save():
        (directory / "result.json").write_text(json.dumps(result, indent=2) + "\n")

    def check(phase):
        result["phase"] = phase
        save()
        with (directory / (phase + ".log")).open("w") as log:
            # Terminate cargo and its test/rustc children before restoring source.
            with subprocess.Popen(command, cwd=ROOT, stdout=log, stderr=subprocess.STDOUT, start_new_session=True) as child:
                try:
                    exit_code = child.wait()
                except BaseException:
                    try:
                        os.killpg(child.pid, signal.SIGKILL)
                    except ProcessLookupError:
                        pass
                    child.wait()
                    raise
        text = (directory / (phase + ".log")).read_text()
        result[phase + "_exit"] = exit_code
        save()
        return exit_code, text

    save()
    try:
        original = path.read_bytes()
        result["original_sha256"] = hashlib.sha256(original).hexdigest()
        changed = mutate(original.decode(), function, old, new).encode()
        result.update({
            "git_head": subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip(),
            "rustc_version": subprocess.check_output(["rustc", "--version"], cwd=ROOT, text=True).strip(),
            "runner_sha256": hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
            "original_sha256": hashlib.sha256(original).hexdigest(),
            "mutant_sha256": hashlib.sha256(changed).hexdigest(),
        })
        (directory / "mutant.patch").write_text("".join(difflib.unified_diff(
            original.decode().splitlines(True), changed.decode().splitlines(True),
            fromfile="a/" + relative, tofile="b/" + relative)))
        exit_code, text = check("baseline")
        if exit_code or "test result: ok. 1 passed;" not in text:
            result.update(result="invalid-baseline", classification_reason="baseline must run and pass exactly one test")
        else:
            result["phase"] = "applying"
            save()
            applied = True
            path.write_bytes(changed)
            exit_code, text = check("mutant")
            infra = next((marker for marker in INFRA_FAILURES if marker in text), None)
            expected = result["expected_failure_marker"] in text
            if exit_code == 0 and "test result: ok. 1 passed;" in text:
                result.update(mutant_result="survived", classification_reason="mutant test passed")
            elif infra:
                result.update(mutant_result="invalid-mutant", classification_reason=f"infrastructure/build failure: {infra}")
            elif exit_code and expected and "test result: FAILED. 0 passed; 1 failed;" in text:
                result.update(mutant_result="killed", classification_reason="the case-specific semantic assertion failed")
            else:
                result.update(mutant_result="invalid-mutant", classification_reason="missing expected semantic failure or exactly one failed test")
            result["phase"] = "restoring"
            save()
            path.write_bytes(original)
            applied = False
            result["restored_sha256"] = hashlib.sha256(path.read_bytes()).hexdigest()
            if result["restored_sha256"] != result["original_sha256"]:
                raise ValueError("restored source hash differs from original")
            exit_code, text = check("restored")
            if exit_code or "test result: ok. 1 passed;" not in text:
                result.update(result="invalid-restored", classification_reason="restored test must pass exactly one test")
            else:
                result["result"] = result["mutant_result"]
        result["phase"] = "complete"
    except BaseException as error:
        result.update(result="interrupted" if isinstance(error, (KeyboardInterrupt, SystemExit)) else "error",
                      error=f"{type(error).__name__}: {error}")
        raise
    finally:
        try:
            if original is not None:
                if applied:
                    path.write_bytes(original)
                result["restored_sha256"] = hashlib.sha256(path.read_bytes()).hexdigest()
                result.setdefault("original_sha256", hashlib.sha256(original).hexdigest())
                result["source_restored"] = result["restored_sha256"] == result["original_sha256"]
                if not result["source_restored"]:
                    result.update(result="invalid-restored", classification_reason="source hash differs from original")
        except BaseException as error:
            result.update(result="restore-error", restore_error=f"{type(error).__name__}: {error}")
            raise
        finally:
            save()
    print(f"{name}: {result['result']} ({directory})", flush=True)
    return result["result"] == "killed"


def shard(names, spec):
    """MUTATION_SHARD=i/n（1 起算）取第 i 段連續切片；連續切讓同一測試 binary 的 mutant 留在同台機器，少重編。"""
    if not spec:
        return names
    index, count = map(int, spec.split("/"))
    if not 1 <= index <= count:
        raise ValueError(f"MUTATION_SHARD must be i/n with 1 <= i <= n: {spec}")
    return names[(index - 1) * len(names) // count:index * len(names) // count]


def main():
    if len(sys.argv) != 2 or sys.argv[1] not in {*CASES, "--list", "all"}:
        print("Usage: scripts/mutate.sh <name|all|--list>", file=sys.stderr)
        return 2
    if sys.argv[1] == "--list":
        print("\n".join(CASES))
        return 0
    output = Path(os.environ.get("MUTATION_OUTPUT_DIR", ROOT / "apps/api/target/mutations")).resolve()
    output.mkdir(parents=True, exist_ok=True)
    # Concurrent runs would mutate the same source and SQLx test databases.
    (ROOT / "apps/api/target").mkdir(parents=True, exist_ok=True)
    with (ROOT / "apps/api/target/mutation.lock").open("w") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            print("Another mutation run is active", file=sys.stderr)
            return 2
        names = shard(list(CASES), os.environ.get("MUTATION_SHARD")) if sys.argv[1] == "all" else [sys.argv[1]]
        return 0 if all([run(name, output) for name in names]) else 1


if __name__ == "__main__":
    # Ctrl-C/SIGTERM reaches finally and restores the original source.
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
    try:
        sys.exit(main())
    except (ValueError, OSError) as error:
        print(error, file=sys.stderr)
        sys.exit(2)
