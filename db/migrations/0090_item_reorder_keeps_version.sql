-- 排序不是品項內容：只改 sort_order（或整列沒變）的更新不推進 updated_at，否則排序後帶 expected_updated_at 編輯必得 409。
DROP TRIGGER wishlist_items_set_updated_at ON wishlist_items;
CREATE TRIGGER wishlist_items_set_updated_at BEFORE UPDATE ON wishlist_items
  FOR EACH ROW WHEN (NEW.sort_order = OLD.sort_order AND NEW.* IS DISTINCT FROM OLD.*)
  EXECUTE FUNCTION set_updated_at();
