-- 救災據點座標（#200，spec 2026-12-29-relief-event-map-design）。既有資料全為 NULL，不回填、不加索引（沒有空間查詢）。
-- CHECK 運算結果為 NULL 會放行，所以每一支都明寫 IS NULL / IS NOT NULL。
ALTER TABLE wishlists ADD COLUMN site_lat double precision, ADD COLUMN site_lng double precision,
  ADD CONSTRAINT wishlists_site_location CHECK (
    (site_lat IS NULL AND site_lng IS NULL)
    OR (site_lat IS NOT NULL AND site_lng IS NOT NULL AND event_id IS NOT NULL
        AND site_lat BETWEEN 21.7 AND 26.5 AND site_lng BETWEEN 118.0 AND 122.3));
