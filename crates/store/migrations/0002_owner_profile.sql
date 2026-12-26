-- Owner profile. Existing owners keep empty values until they fill them in Settings.

ALTER TABLE owner ADD COLUMN full_name TEXT NOT NULL DEFAULT '';
ALTER TABLE owner ADD COLUMN email TEXT NOT NULL DEFAULT '';
