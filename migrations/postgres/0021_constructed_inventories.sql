CREATE TABLE IF NOT EXISTS constructed_inventory_inputs (
  inventory_id TEXT NOT NULL REFERENCES inventories(id) ON DELETE CASCADE,
  input_inventory_id TEXT NOT NULL REFERENCES inventories(id) ON DELETE RESTRICT,
  position INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (inventory_id, position),
  UNIQUE (inventory_id, input_inventory_id)
);
CREATE INDEX IF NOT EXISTS idx_constructed_inventory_inputs_input
  ON constructed_inventory_inputs(input_inventory_id);
