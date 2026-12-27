ALTER TABLE frontier_processing_recipes
    ADD COLUMN ingredients jsonb,
    ADD COLUMN profession text NOT NULL DEFAULT 'processing'
        CHECK (profession IN ('processing','cooking','alchemy'));

UPDATE frontier_processing_recipes
SET ingredients = jsonb_build_array(
    jsonb_build_object('item',ingredient,'quantity',quantity)
) || CASE
    WHEN second_ingredient IS NULL THEN '[]'::jsonb
    ELSE jsonb_build_array(jsonb_build_object('item',second_ingredient,'quantity',1))
END,
profession = CASE WHEN cooked THEN 'cooking' ELSE 'processing' END;

ALTER TABLE frontier_processing_recipes
    ALTER COLUMN ingredients SET NOT NULL,
    ADD CONSTRAINT frontier_recipe_ingredients_array
        CHECK (jsonb_typeof(ingredients)='array'
            AND jsonb_array_length(ingredients) BETWEEN 1 AND 4);

INSERT INTO frontier_processing_recipes
    (item,ingredient,quantity,minutes,shelf_hours,price,second_ingredient,cooked,ingredients,profession)
VALUES
    ('floating_core','stone',4,10,NULL,80,'iron_ingot',false,
        '[{"item":"stone","quantity":4},{"item":"iron_ingot","quantity":2}]','alchemy'),
    ('rune_ferry','plank',4,30,NULL,500,'floating_core',false,
        '[{"item":"plank","quantity":4},{"item":"floating_core","quantity":1},{"item":"iron_ingot","quantity":2}]','alchemy'),
    ('levitating_cart','plank',6,40,NULL,750,'floating_core',false,
        '[{"item":"plank","quantity":6},{"item":"floating_core","quantity":1},{"item":"iron_ingot","quantity":4}]','alchemy'),
    ('moonloom','plank',3,30,NULL,350,'floating_core',false,
        '[{"item":"plank","quantity":3},{"item":"floating_core","quantity":1},{"item":"iron_ingot","quantity":2},{"item":"cotton_thread","quantity":1}]','alchemy');

INSERT INTO frontier_market_prices(world_id,day,item,price,group_size,doubled,source_version)
SELECT d.world_id,d.day,r.item,r.price,1,false,NULL
FROM frontier_market_days d
CROSS JOIN frontier_processing_recipes r
WHERE r.item IN ('floating_core','rune_ferry','levitating_cart','moonloom')
ON CONFLICT DO NOTHING;

INSERT INTO frontier_production_plans(id,title,steps) VALUES
    ('rune_ferry_from_raw','符文渡舟',
     '[{"recipe":"plank","depends":[]},{"recipe":"iron_ingot","depends":[]},{"recipe":"floating_core","depends":["iron_ingot"]},{"recipe":"rune_ferry","depends":["plank","iron_ingot","floating_core"]}]'),
    ('levitating_cart_from_raw','浮石货车',
     '[{"recipe":"plank","depends":[]},{"recipe":"iron_ingot","depends":[]},{"recipe":"floating_core","depends":["iron_ingot"]},{"recipe":"levitating_cart","depends":["plank","iron_ingot","floating_core"]}]'),
    ('moonloom_from_raw','月梭织机',
     '[{"recipe":"plank","depends":[]},{"recipe":"iron_ingot","depends":[]},{"recipe":"floating_core","depends":["iron_ingot"]},{"recipe":"cotton_thread","depends":[]},{"recipe":"moonloom","depends":["plank","iron_ingot","floating_core","cotton_thread"]}]');

INSERT INTO game_schema VALUES(42);
