-- A join ticket is asked for by server key, on the path of every join: the key before a rotation
-- has to be found as fast as the bound one (services.md §4).
CREATE INDEX IF NOT EXISTS license_previous_key ON license.license (previous_key)
  WHERE previous_key IS NOT NULL;
