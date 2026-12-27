ALTER TABLE messages ADD COLUMN image_description TEXT
CHECK(image_description IS NULL OR (role IS 'user' AND has_image=1 AND length(image_description) BETWEEN 1 AND 600));
