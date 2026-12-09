-- Migration V17: Add operation_templates table for saving field combinations
CREATE TABLE operation_templates (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    kind TEXT NOT NULL CHECK (kind IN ('income', 'expense')),
    name TEXT NOT NULL,
    name_key TEXT NOT NULL,
    operation_date TEXT,
    amount TEXT,
    currency TEXT REFERENCES currencies(code),
    income_category_id INTEGER REFERENCES income_categories(id) ON DELETE RESTRICT,
    expense_category_id INTEGER REFERENCES expense_categories(id) ON DELETE RESTRICT,
    payment_document_id INTEGER REFERENCES payment_documents(id) ON DELETE RESTRICT,
    expense_place_id INTEGER REFERENCES expense_places(id) ON DELETE RESTRICT,
    affects_deposit_rate INTEGER CHECK (affects_deposit_rate IN (0, 1)),
    comment TEXT,
    UNIQUE(kind, name_key)
);

CREATE INDEX idx_templates_kind ON operation_templates(kind);
CREATE INDEX idx_templates_name_key ON operation_templates(name_key);