-- Our profile's `regionCode`: the country of the ShopService `Locale` that lists owned
-- sticker and emoji products (docs/src/prepare/line-api.md §4.11).
ALTER TABLE profile ADD COLUMN region_code TEXT;
