ALTER TABLE frontier_processing_recipes ADD COLUMN second_ingredient text,
    ADD COLUMN cooked boolean NOT NULL DEFAULT false;
INSERT INTO frontier_processing_recipes(item,ingredient,quantity,minutes,shelf_hours,price,second_ingredient,cooked) VALUES
    ('bread','flour',1,5,12,16,NULL,true),
    ('fisher_meal','rice',1,8,12,26,'fish',true),
    ('pumpkin_soup','crop:11',1,8,12,62,'crop:4',true);
INSERT INTO frontier_market_prices(world_id,day,item,price,group_size,doubled,source_version)
SELECT d.world_id,d.day,r.item,r.price,1,false,NULL FROM frontier_market_days d CROSS JOIN frontier_processing_recipes r WHERE r.cooked ON CONFLICT DO NOTHING;
ALTER TABLE frontier_processing_jobs ADD COLUMN cook_level integer CHECK(cook_level BETWEEN 0 AND 5);
ALTER TABLE inventory_batches ADD COLUMN cook_level integer CHECK(cook_level BETWEEN 0 AND 5);
ALTER TABLE frontier_market_lots ADD COLUMN cook_level integer CHECK(cook_level BETWEEN 0 AND 5);
ALTER TABLE frontier_granary_batches ADD COLUMN cook_level integer CHECK(cook_level BETWEEN 0 AND 5);
ALTER TABLE farm_cells ADD COLUMN duration_ms integer CHECK(duration_ms>0);
CREATE TABLE frontier_food_effects (
    resident text PRIMARY KEY REFERENCES players,
    item text NOT NULL CHECK(item IN ('bread','fisher_meal','pumpkin_soup')),
    expires_at timestamptz NOT NULL
);
INSERT INTO game_schema VALUES(37);
