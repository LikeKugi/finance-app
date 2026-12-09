use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::{NaiveDate, Utc};
use finance_core::{
    canonical_amount, rebase_exchange_rate, summarize_analysis_slice, validate_currency_code,
    validate_exchange_rate, AnalysisSlice, AnalysisSliceItem, AnalysisSliceQuery,
    AnalysisSliceReport, AnalysisTransaction, Bank, Category, Currency, CurrencyDefinition,
    DatedAnalysisTransaction, ExpensePlace, FinancialTransaction, InterestDestination,
    LinkedSavingsAccount, OperationTemplate, OperationTemplateDetails, PaymentCardType,
    PaymentDocument, PaymentDocumentDetails, PaymentDocumentFilter, PaymentSystem,
    RegularExpenseFilter, SavingsAccount, SavingsDetails, SavingsTerm, TransactionAmount,
    TransactionKind, TransferDetails, TransferEndpoint, TransferOperationType, TransferRecord,
    ANALYSIS_UNSPECIFIED_GROUP_ID,
};
use rusqlite::backup::Backup;
use rusqlite::{
    params, types::Type, Connection, OpenFlags, OptionalExtension, TransactionBehavior,
};
use rust_decimal::Decimal;
use std::collections::HashMap;

const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        sql: include_str!("../migrations/V1__initial.sql"),
    },
    Migration {
        version: 2,
        sql: include_str!("../migrations/V2__transactions_and_directories.sql"),
    },
    Migration {
        version: 3,
        sql: include_str!("../migrations/V3__savings.sql"),
    },
    Migration {
        version: 4,
        sql: include_str!("../migrations/V4__payment_documents.sql"),
    },
    Migration {
        version: 5,
        sql: include_str!("../migrations/V5__savings_dates.sql"),
    },
    Migration {
        version: 6,
        sql: include_str!("../migrations/V6__income_card_balances.sql"),
    },
    Migration {
        version: 7,
        sql: include_str!("../migrations/V7__expense_cards.sql"),
    },
    Migration {
        version: 8,
        sql: include_str!("../migrations/V8__currencies.sql"),
    },
    Migration {
        version: 9,
        sql: include_str!("../migrations/V9__savings_currency.sql"),
    },
    Migration {
        version: 10,
        sql: include_str!("../migrations/V10__expense_card_balances.sql"),
    },
    Migration {
        version: 11,
        sql: include_str!("../migrations/V11__expense_places_and_card_names.sql"),
    },
    Migration {
        version: 12,
        sql: include_str!("../migrations/V12__transfers.sql"),
    },
    Migration {
        version: 13,
        sql: include_str!("../migrations/V13__payment_document_next_payment.sql"),
    },
    Migration {
        version: 14,
        sql: include_str!("../migrations/V14__prices.sql"),
    },
    Migration {
        version: 15,
        sql: include_str!("../migrations/V15__other_interest_destination.sql"),
    },
    Migration {
        version: 16,
        sql: include_str!("../migrations/V16__expense_categories_regular.sql"),
    },
    Migration {
        version: 17,
        sql: include_str!("../migrations/V17__operation_templates.sql"),
    },
];

struct Migration {
    version: i64,
    sql: &'static str,
}

struct CategorySeed {
    name: &'static str,
    children: &'static [CategorySeed],
}

const fn category_seed(name: &'static str, children: &'static [CategorySeed]) -> CategorySeed {
    CategorySeed { name, children }
}

const INCOME_CATEGORY_SEED: &[CategorySeed] = &[
    category_seed(
        "Зарплата",
        &[
            category_seed("Оклад", &[]),
            category_seed("Премия", &[]),
            category_seed("Отпускные", &[]),
        ],
    ),
    category_seed(
        "Фриланс",
        &[
            category_seed("Проекты", &[]),
            category_seed("Консультации", &[]),
        ],
    ),
    category_seed(
        "Инвестиции",
        &[
            category_seed("Дивиденды", &[]),
            category_seed("Купоны", &[]),
            category_seed("Проценты", &[]),
        ],
    ),
    category_seed("Подарки", &[]),
    category_seed("Прочие доходы", &[]),
];

const EXPENSE_CATEGORY_SEED: &[CategorySeed] = &[
    category_seed(
        "Продукты",
        &[
            category_seed(
                "Супермаркеты",
                &[
                    category_seed("Гипермаркеты", &[]),
                    category_seed("Магазины у дома", &[]),
                ],
            ),
            category_seed("Рынки", &[]),
            category_seed("Доставка продуктов", &[]),
        ],
    ),
    category_seed(
        "Кафе и рестораны",
        &[
            category_seed("Кафе", &[]),
            category_seed(
                "Рестораны",
                &[
                    category_seed("Бизнес-ланчи", &[]),
                    category_seed("Ужины", &[]),
                ],
            ),
            category_seed("Фастфуд", &[]),
            category_seed("Кофейни", &[]),
        ],
    ),
    category_seed(
        "Транспорт",
        &[
            category_seed("Общественный транспорт", &[]),
            category_seed("Такси", &[]),
            category_seed(
                "Личный автомобиль",
                &[
                    category_seed("Топливо", &[]),
                    category_seed("Обслуживание", &[]),
                    category_seed("Страховка", &[]),
                ],
            ),
        ],
    ),
    category_seed(
        "Жильё и ЖКХ",
        &[
            category_seed("Аренда", &[]),
            category_seed("Ипотека", &[]),
            category_seed(
                "Коммунальные услуги",
                &[
                    category_seed("Электричество", &[]),
                    category_seed("Вода", &[]),
                    category_seed("Отопление", &[]),
                    category_seed("Вывоз мусора", &[]),
                ],
            ),
        ],
    ),
    category_seed(
        "Связь и интернет",
        &[
            category_seed(
                "Мобильная связь",
                &[category_seed("Тариф", &[]), category_seed("Роуминг", &[])],
            ),
            category_seed("Домашний интернет", &[]),
            category_seed("Подписки", &[]),
        ],
    ),
    category_seed(
        "Здоровье",
        &[
            category_seed("Аптеки", &[]),
            category_seed(
                "Врачи",
                &[
                    category_seed("Стоматология", &[]),
                    category_seed("Анализы", &[]),
                ],
            ),
            category_seed("Страхование здоровья", &[]),
        ],
    ),
    category_seed(
        "Одежда",
        &[
            category_seed("Мужская одежда", &[]),
            category_seed("Женская одежда", &[]),
            category_seed(
                "Обувь",
                &[
                    category_seed("Кроссовки", &[]),
                    category_seed("Классическая обувь", &[]),
                ],
            ),
            category_seed("Аксессуары", &[]),
        ],
    ),
    category_seed(
        "Электроника",
        &[
            category_seed("Бытовая техника", &[]),
            category_seed(
                "Компьютеры",
                &[
                    category_seed("Ноутбуки", &[]),
                    category_seed("Комплектующие", &[]),
                ],
            ),
            category_seed("Гаджеты", &[]),
        ],
    ),
    category_seed(
        "Дом и уют",
        &[
            category_seed(
                "Мебель",
                &[
                    category_seed("Корпусная мебель", &[]),
                    category_seed("Мягкая мебель", &[]),
                ],
            ),
            category_seed("Текстиль", &[]),
            category_seed("Посуда", &[]),
            category_seed("Хозтовары", &[]),
        ],
    ),
    category_seed(
        "Развлечения",
        &[
            category_seed("Кино и театр", &[]),
            category_seed("Концерты", &[]),
            category_seed(
                "Игры",
                &[
                    category_seed("Видеоигры", &[]),
                    category_seed("Настольные игры", &[]),
                ],
            ),
            category_seed("Хобби", &[]),
        ],
    ),
    category_seed(
        "Спорт и фитнес",
        &[
            category_seed("Абонемент", &[]),
            category_seed("Спортивная одежда", &[]),
            category_seed(
                "Инвентарь",
                &[
                    category_seed("Тренажёры", &[]),
                    category_seed("Аксессуары", &[]),
                ],
            ),
        ],
    ),
    category_seed(
        "Образование",
        &[
            category_seed("Курсы", &[]),
            category_seed(
                "Книги",
                &[
                    category_seed("Художественная литература", &[]),
                    category_seed("Профессиональная литература", &[]),
                ],
            ),
            category_seed("Репетиторы", &[]),
        ],
    ),
    category_seed(
        "Дети",
        &[
            category_seed("Детский сад", &[]),
            category_seed("Школа", &[]),
            category_seed(
                "Игрушки",
                &[
                    category_seed("Развивающие", &[]),
                    category_seed("Конструкторы", &[]),
                ],
            ),
            category_seed("Детская одежда", &[]),
        ],
    ),
    category_seed(
        "Животные",
        &[
            category_seed("Корма", &[]),
            category_seed(
                "Ветеринария",
                &[
                    category_seed("Прививки", &[]),
                    category_seed("Лечение", &[]),
                ],
            ),
            category_seed("Уход", &[]),
        ],
    ),
    category_seed(
        "Путешествия",
        &[
            category_seed("Авиабилеты", &[]),
            category_seed(
                "Отели",
                &[
                    category_seed("Гостиницы", &[]),
                    category_seed("Апартаменты", &[]),
                ],
            ),
            category_seed("Экскурсии", &[]),
            category_seed("Трансферы", &[]),
        ],
    ),
    category_seed(
        "Подарки",
        &[
            category_seed("Подарки близким", &[]),
            category_seed("Праздники", &[]),
            category_seed("Цветы", &[]),
        ],
    ),
    category_seed(
        "Красота",
        &[
            category_seed("Парикмахерская", &[]),
            category_seed("Косметика", &[]),
            category_seed("Маникюр", &[]),
        ],
    ),
    category_seed(
        "Финансы",
        &[
            category_seed("Комиссии банков", &[]),
            category_seed("Проценты по кредитам", &[]),
            category_seed("Страхование", &[]),
        ],
    ),
    category_seed(
        "Работа",
        &[
            category_seed("Канцелярия", &[]),
            category_seed("Обеды на работе", &[]),
            category_seed("Обучение", &[]),
        ],
    ),
    category_seed(
        "Ремонт",
        &[
            category_seed("Материалы", &[]),
            category_seed("Работы", &[]),
            category_seed("Инструменты", &[]),
        ],
    ),
    category_seed("Налоги", &[]),
    category_seed("Штрафы", &[]),
    category_seed("Благотворительность", &[]),
    category_seed("Садоводство", &[]),
    category_seed("Услуги", &[]),
    category_seed("Госуслуги", &[]),
    category_seed("Интернет-магазины", &[]),
    category_seed("Доставка", &[]),
    category_seed("Прочие расходы", &[]),
    category_seed("Непредвиденные расходы", &[]),
];

/// SQLite connection type used by the desktop application.
pub type Database = Connection;

#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("Ошибка SQLite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("Ошибка файловой системы: {0}")]
    Io(#[from] std::io::Error),
    #[error("Версия схемы базы данных {found} новее поддерживаемой {supported}")]
    UnsupportedSchemaVersion { found: i64, supported: i64 },
    #[error("Структура базы данных не распознана; данные не изменены")]
    UnrecognizedSchema,
    #[error("История миграций повреждена; данные не изменены")]
    InvalidMigrationHistory,
    #[error("Файл базы данных не прошёл проверку целостности: {0}")]
    InvalidDatabaseIntegrity(String),
    #[error("Выбранный файл не содержит базы данных FinanceApp")]
    InvalidDatabaseSnapshot,
    #[error("Файл резервной копии уже существует; выберите другое имя")]
    BackupDestinationExists,
    #[error("Не удалось подготовить импорт: рядом с базой уже есть незавершённое восстановление")]
    ImportRecoveryInProgress,
    #[error("База данных изменилась во время подготовки обновления; повторите запуск")]
    ConcurrentDatabaseModification,
    #[error("Баланс изменился после открытия формы. Закройте форму и откройте её заново")]
    ConcurrentBalanceModification,
    #[error("Проверка внешних ключей после миграции не пройдена: {0}")]
    ForeignKeyIntegrity(String),
    #[error("Сумма должна быть положительным числом")]
    InvalidAmount,
    #[error("Размер следующего платежа не может быть отрицательным")]
    InvalidNextPaymentAmount,
    #[error("Флаг регулярных расходов можно задать только категории расходов")]
    InvalidCategoryRegularFlag,
    #[error("Категория не найдена или неактивна")]
    CategoryUnavailable,
    #[error("Место траты не найдено")]
    ExpensePlaceUnavailable,
    #[error("Место покупки не найдено")]
    PriceExpensePlaceUnavailable,
    #[error("Запись используется и не может быть удалена")]
    EntityInUse,
    #[error("Перемещение категории создаёт цикл")]
    CategoryCycle,
    #[error("Название не может быть пустым")]
    EmptyName,
    #[error("Банк не найден")]
    SavingsBankUnavailable,
    #[error("Банк платёжной карты не найден")]
    PaymentDocumentBankUnavailable,
    #[error("Следующий платёж можно изменить только у кредитной карты")]
    PaymentDocumentCreditOnly,
    #[error("Одно или несколько накоплений не найдены")]
    PaymentDocumentSavingsUnavailable,
    #[error("Банк платёжной карты и выбранных накоплений должен совпадать")]
    PaymentDocumentSavingsBankMismatch,
    #[error("Начало периода не может быть позже его окончания")]
    InvalidAnalysisDateRange,
    #[error("Начало периода не может быть позже его окончания")]
    InvalidTransactionDateRange,
    #[error("Выберите дебетовую карту с валютой, совпадающей с валютой дохода")]
    IncomeCardUnavailable,
    #[error("Валюта расхода должна совпадать с валютой карты; для учёта расхода карта также должна влиять на ставку")]
    ExpenseCardUnavailable,
    #[error("Недостаточно средств на дебетовой карте для операции")]
    InsufficientCardBalance,
    #[error("Не удалось точно рассчитать баланс карты: переполнение или недостаточная точность")]
    CardBalanceOverflow,
    #[error("Карта связана с доходами: нельзя удалить её или изменить её тип и валюту")]
    IncomeCardInUse,
    #[error("Карта связана с расходами: нельзя удалить её, изменить её валюту или отключить влияние на ставку")]
    ExpenseCardInUse,
    #[error("Нельзя изменить тип дебетовой карты на кредитную: с её баланса уже списаны расходы")]
    AppliedExpenseCardType,
    #[error("Валюта не найдена")]
    CurrencyNotFound,
    #[error("Основную валюту нельзя удалить; сначала выберите другую основную валюту")]
    PrimaryCurrencyCannotDelete,
    #[error("Валюта используется доходами, расходами или платёжными картами")]
    CurrencyInUse,
    #[error("Валюта с таким кодом уже существует")]
    CurrencyAlreadyExists,
    #[error("Для выбранной основной валюты не задан курс")]
    PrimaryCurrencyRateUnavailable,
    #[error("Для основной валюты нельзя задать курс относительно самой себя")]
    PrimaryCurrencyRateImmutable,
    #[error("В базе данных должна быть ровно одна основная валюта")]
    InvalidPrimaryCurrencyConfiguration,
    #[error("Недостаточно средств на счёте для перевода")]
    InsufficientFunds,
    #[error("Не удалось точно рассчитать остаток счёта при переводе: переполнение или недостаточная точность")]
    TransferOverflow,
    #[error("Валюта перевода не совпадает с валютой счёта")]
    TransferCurrencyMismatch,
    #[error("Кредитные карты не участвуют в переводах")]
    TransferCreditCardForbidden,
    #[error("Источник и получатель перевода должны быть разными счетами")]
    TransferSameAccount,
    #[error("Счёт используется в переводах и не может быть удалён или изменён")]
    TransferAccountInUse,
    #[error("Неактивное накопление нельзя выбрать для перевода")]
    TransferSavingsInactive,
    #[error("Ошибка расчёта отчёта: {0}")]
    Analysis(#[from] finance_core::AnalysisError),
    #[error(transparent)]
    Domain(#[from] finance_core::DomainError),
}

/// Opens the database, enables foreign keys, and applies supported migrations automatically.
/// Before upgrading a recognized older schema, creates an adjacent consistent SQLite backup.
/// An unrecognized non-empty database is rejected without modifying its contents.
pub fn initialize(path: &Path) -> Result<Connection, DbError> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }

    let mut connection = Connection::open(path)?;
    connection.busy_timeout(Duration::from_secs(5))?;
    connection.execute_batch("PRAGMA foreign_keys = ON;")?;
    apply_migrations(&mut connection, path)?;

    Ok(connection)
}

/// Reads an application setting from the existing settings table.
pub fn get_app_setting(connection: &Connection, key: &str) -> Result<Option<String>, DbError> {
    Ok(connection
        .query_row(
            "SELECT value FROM app_settings WHERE key = ?1",
            [key],
            |row| row.get(0),
        )
        .optional()?)
}

/// Returns application preferences; MCP access credentials are stored outside this database.
pub fn list_app_settings(connection: &Connection) -> Result<Vec<(String, String)>, DbError> {
    let mut statement = connection.prepare("SELECT key, value FROM app_settings ORDER BY key")?;
    let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// Stores an application setting without changing the database schema.
pub fn set_app_setting(connection: &Connection, key: &str, value: &str) -> Result<(), DbError> {
    connection.execute(
        "INSERT INTO app_settings (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

/// Exports the whole database as a consistent SQLite snapshot without replacing an existing file.
pub fn export_database_backup(connection: &Connection, destination: &Path) -> Result<(), DbError> {
    if destination.exists() {
        return Err(DbError::BackupDestinationExists);
    }

    let temporary_path = create_temporary_file_near(destination, "export")?;
    let result = (|| {
        create_consistent_copy(connection, &temporary_path)?;
        validate_database(&temporary_path)?;
        match fs::hard_link(&temporary_path, destination) {
            Ok(()) => {
                fs::remove_file(&temporary_path)?;
                Ok(())
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                Err(DbError::BackupDestinationExists)
            }
            Err(error) => Err(error.into()),
        }
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary_path);
    }
    result
}

/// Opens the live database read-only and exports a consistent SQLite snapshot.
pub fn export_database_backup_from_path(
    database_path: &Path,
    destination: &Path,
) -> Result<(), DbError> {
    let connection = Connection::open_with_flags(database_path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    connection.busy_timeout(Duration::from_secs(5))?;
    export_database_backup(&connection, destination)
}

/// Validates and stages a complete SQLite backup for import after the app closes its connections.
pub fn stage_database_import(source: &Path, database_path: &Path) -> Result<(), DbError> {
    let pending_path = pending_import_path(database_path);
    if pending_path.exists() {
        return Err(DbError::ImportRecoveryInProgress);
    }

    let source_connection = Connection::open_with_flags(source, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    source_connection.busy_timeout(Duration::from_secs(5))?;
    validate_database_connection(&source_connection)?;

    let work_directory = create_import_work_directory(database_path)?;
    let candidate_path = work_directory.join("candidate.db");
    let result = (|| {
        create_consistent_copy(&source_connection, &candidate_path)?;
        validate_database_snapshot(&candidate_path)?;

        let migrated_candidate = initialize(&candidate_path)?;
        drop(migrated_candidate);
        validate_database(&candidate_path)?;

        for entry in fs::read_dir(&work_directory)? {
            let entry = entry?;
            if entry.path() != candidate_path {
                fs::remove_file(entry.path())?;
            }
        }

        fs::rename(&candidate_path, &pending_path)?;
        if let Err(error) = fs::remove_dir(&work_directory) {
            let _ = fs::remove_file(&pending_path);
            return Err(error.into());
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&work_directory);
    }
    result
}

/// Reports whether a staged import is waiting for the application to close.
pub fn has_pending_database_import(database_path: &Path) -> bool {
    pending_import_path(database_path).exists()
}

/// Installs a previously validated snapshot, retaining a consistent backup of the current database.
pub fn restore_pending_database_import(database_path: &Path) -> Result<bool, DbError> {
    recover_interrupted_import(database_path)?;

    let pending_path = pending_import_path(database_path);
    if !pending_path.exists() {
        return Ok(false);
    }
    validate_database(&pending_path)?;

    let rollback_path = rollback_import_path(database_path);
    if rollback_path.exists() {
        return Err(DbError::ImportRecoveryInProgress);
    }

    if database_path.exists() {
        let current_database =
            Connection::open_with_flags(database_path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let backup_path = unique_sibling_path(database_path, "before-import")?;
        export_database_backup(&current_database, &backup_path)?;
        drop(current_database);
        fs::rename(database_path, &rollback_path)?;
    }

    if let Err(error) = fs::rename(&pending_path, database_path) {
        if rollback_path.exists() {
            fs::rename(&rollback_path, database_path)?;
        }
        return Err(error.into());
    }

    if rollback_path.exists() {
        fs::remove_file(rollback_path)?;
    }
    Ok(true)
}

fn create_consistent_copy(source: &Connection, destination: &Path) -> Result<(), DbError> {
    let mut target = Connection::open(destination)?;
    target.busy_timeout(Duration::from_secs(5))?;
    {
        let backup = Backup::new(source, &mut target)?;
        backup.run_to_completion(128, Duration::from_millis(10), None)?;
    }
    validate_database_connection(&target)?;
    Ok(())
}

fn validate_database(path: &Path) -> Result<(), DbError> {
    let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    connection.busy_timeout(Duration::from_secs(5))?;
    validate_database_connection(&connection)?;
    validate_current_schema(&connection)
}

fn validate_database_snapshot(path: &Path) -> Result<(), DbError> {
    let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    connection.busy_timeout(Duration::from_secs(5))?;
    validate_database_connection(&connection)
}

fn validate_database_connection(connection: &Connection) -> Result<(), DbError> {
    let integrity =
        connection.query_row("PRAGMA integrity_check", [], |row| row.get::<_, String>(0))?;
    if integrity != "ok" {
        return Err(DbError::InvalidDatabaseIntegrity(integrity));
    }

    let foreign_key_violation =
        connection.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
            row.get::<_, i64>(0)
        })?;
    if foreign_key_violation > 0 {
        return Err(DbError::ForeignKeyIntegrity(
            "обнаружены нарушения ссылочной целостности".to_owned(),
        ));
    }

    if detect_migration_version(connection)?.is_none() {
        return Err(DbError::InvalidDatabaseSnapshot);
    }
    Ok(())
}

fn validate_current_schema(connection: &Connection) -> Result<(), DbError> {
    let current_version = MIGRATIONS.last().map_or(0, |migration| migration.version);
    if detect_migration_version(connection)? != Some(current_version) {
        return Err(DbError::InvalidDatabaseSnapshot);
    }

    for table in [
        "app_settings",
        "banks",
        "income_categories",
        "expense_categories",
        "incomes",
        "expenses",
        "savings",
        "payment_documents",
        "document_rate_links",
        "currencies",
    ] {
        let exists = connection.query_row(
            "SELECT EXISTS (
                SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1
            )",
            [table],
            |row| row.get::<_, bool>(0),
        )?;
        if !exists {
            return Err(DbError::InvalidDatabaseSnapshot);
        }
    }
    Ok(())
}

fn create_temporary_file_near(path: &Path, purpose: &str) -> Result<PathBuf, DbError> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("database.db");

    for attempt in 0..100 {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos();
        let temporary_path = parent.join(format!(
            ".{file_name}.{purpose}-{}-{timestamp}-{attempt}.tmp",
            std::process::id()
        ));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary_path)
        {
            Ok(_) => return Ok(temporary_path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        }
    }

    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "не удалось создать временный файл для операции с базой данных",
    )
    .into())
}

fn create_import_work_directory(database_path: &Path) -> Result<PathBuf, DbError> {
    let parent = database_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    for attempt in 0..100 {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos();
        let work_directory = parent.join(format!(
            ".financeapp-import-{}-{timestamp}-{attempt}",
            std::process::id()
        ));
        match fs::create_dir(&work_directory) {
            Ok(()) => return Ok(work_directory),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        }
    }

    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "не удалось создать временный каталог для импорта",
    )
    .into())
}

fn pending_import_path(database_path: &Path) -> PathBuf {
    let mut file_name = database_path
        .file_name()
        .unwrap_or_else(|| std::ffi::OsStr::new("data.db"))
        .to_os_string();
    file_name.push(".import-pending");
    database_path.with_file_name(file_name)
}

fn rollback_import_path(database_path: &Path) -> PathBuf {
    let mut file_name = database_path
        .file_name()
        .unwrap_or_else(|| std::ffi::OsStr::new("data.db"))
        .to_os_string();
    file_name.push(".import-rollback");
    database_path.with_file_name(file_name)
}

fn recover_interrupted_import(database_path: &Path) -> Result<(), DbError> {
    let rollback_path = rollback_import_path(database_path);
    if !rollback_path.exists() {
        return Ok(());
    }

    if !database_path.exists() {
        fs::rename(rollback_path, database_path)?;
        return Ok(());
    }

    let recovered_path = unique_sibling_path(database_path, "recovered-import")?;
    fs::rename(rollback_path, recovered_path)?;
    Ok(())
}

fn unique_sibling_path(path: &Path, label: &str) -> Result<PathBuf, DbError> {
    let file_stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("database");
    for attempt in 0..100 {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos();
        let candidate =
            path.with_file_name(format!("{file_stem}.{label}-{timestamp}-{attempt}.db"));
        if !candidate.exists() {
            return Ok(candidate);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "не удалось выбрать свободное имя файла резервной копии",
    )
    .into())
}

/// Returns the configured currencies, including the primary currency and known rates.
pub fn list_currencies(connection: &Connection) -> Result<Vec<CurrencyDefinition>, DbError> {
    let mut statement = connection.prepare(
        "SELECT code, name, is_primary, rate_to_primary, rate_date
         FROM currencies
         ORDER BY is_primary DESC, code",
    )?;
    let currencies = statement
        .query_map([], |row| {
            let rate_text = row.get::<_, Option<String>>(3)?;
            let rate_to_primary = rate_text
                .map(|rate| {
                    Decimal::from_str(&rate).map_err(|error| {
                        rusqlite::Error::FromSqlConversionFailure(3, Type::Text, Box::new(error))
                    })
                })
                .transpose()?;
            let date_text = row.get::<_, Option<String>>(4)?;
            let rate_date = date_text
                .map(|date| {
                    NaiveDate::parse_from_str(&date, "%Y-%m-%d").map_err(|error| {
                        rusqlite::Error::FromSqlConversionFailure(4, Type::Text, Box::new(error))
                    })
                })
                .transpose()?;
            Ok(CurrencyDefinition {
                code: row.get(0)?,
                name: row.get(1)?,
                is_primary: row.get(2)?,
                rate_to_primary,
                rate_date,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(currencies)
}

/// Lists currencies referenced by income, expense, or payment-document records.
pub fn list_used_currency_codes(connection: &Connection) -> Result<Vec<String>, DbError> {
    let mut statement = connection.prepare(
        "SELECT currency FROM incomes
         UNION SELECT currency FROM expenses
         UNION SELECT currency FROM payment_documents WHERE currency IS NOT NULL
         ORDER BY currency",
    )?;
    let currencies = statement
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(currencies)
}

/// Adds a currency with no known rate relative to the current primary currency.
pub fn add_currency(connection: &Connection, code: &str, name: &str) -> Result<(), DbError> {
    validate_currency_code(code)?;
    if name.trim().is_empty() {
        return Err(DbError::EmptyName);
    }
    match connection.execute(
        "INSERT INTO currencies (code, name) VALUES (?1, ?2)",
        params![code, name.trim()],
    ) {
        Ok(_) => {}
        Err(rusqlite::Error::SqliteFailure(error, _))
            if error.code == rusqlite::ErrorCode::ConstraintViolation =>
        {
            return Err(DbError::CurrencyAlreadyExists);
        }
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

/// Deletes a currency only when it is neither primary nor referenced by financial records.
pub fn delete_currency(connection: &Connection, code: &str) -> Result<(), DbError> {
    validate_currency_code(code)?;
    let is_primary = connection
        .query_row(
            "SELECT is_primary FROM currencies WHERE code = ?1",
            [code],
            |row| row.get::<_, bool>(0),
        )
        .optional()?
        .ok_or(DbError::CurrencyNotFound)?;
    if is_primary {
        return Err(DbError::PrimaryCurrencyCannotDelete);
    }

    let is_in_use = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM incomes WHERE currency = ?1)
             OR EXISTS(SELECT 1 FROM expenses WHERE currency = ?1)
             OR EXISTS(SELECT 1 FROM payment_documents WHERE currency = ?1)",
        [code],
        |row| row.get::<_, bool>(0),
    )?;
    if is_in_use {
        return Err(DbError::CurrencyInUse);
    }

    let deleted = match connection.execute("DELETE FROM currencies WHERE code = ?1", [code]) {
        Ok(deleted) => deleted,
        Err(rusqlite::Error::SqliteFailure(error, _))
            if error.code == rusqlite::ErrorCode::ConstraintViolation =>
        {
            return Err(DbError::CurrencyInUse);
        }
        Err(error) => return Err(error.into()),
    };
    if deleted == 0 {
        return Err(DbError::CurrencyNotFound);
    }
    Ok(())
}

/// Sets a non-primary currency's positive rate and the date the rate applies to.
pub fn set_currency_exchange_rate(
    connection: &Connection,
    code: &str,
    rate: Decimal,
    rate_date: NaiveDate,
) -> Result<(), DbError> {
    validate_currency_code(code)?;
    validate_exchange_rate(rate)?;
    let is_primary = connection
        .query_row(
            "SELECT is_primary FROM currencies WHERE code = ?1",
            [code],
            |row| row.get::<_, bool>(0),
        )
        .optional()?
        .ok_or(DbError::CurrencyNotFound)?;
    if is_primary {
        return Err(DbError::PrimaryCurrencyRateImmutable);
    }
    connection.execute(
        "UPDATE currencies SET rate_to_primary = ?1, rate_date = ?2 WHERE code = ?3",
        params![
            canonical_amount(rate),
            rate_date.format("%Y-%m-%d").to_string(),
            code
        ],
    )?;
    Ok(())
}

/// Changes the primary currency and rebases all known rates atomically.
///
/// The target currency must have a known rate. Currencies without a known rate remain
/// unknown; transaction amounts are not modified.
pub fn set_primary_currency(connection: &Connection, code: &str) -> Result<(), DbError> {
    validate_currency_code(code)?;
    let transaction =
        rusqlite::Transaction::new_unchecked(connection, TransactionBehavior::Immediate)?;
    let currencies = list_currencies(&transaction)?;
    if currencies
        .iter()
        .filter(|currency| currency.is_primary)
        .count()
        != 1
    {
        return Err(DbError::InvalidPrimaryCurrencyConfiguration);
    }
    let target = currencies
        .iter()
        .find(|currency| currency.code == code)
        .ok_or(DbError::CurrencyNotFound)?;
    if target.is_primary {
        transaction.commit()?;
        return Ok(());
    }
    let new_primary_rate = target
        .rate_to_primary
        .ok_or(DbError::PrimaryCurrencyRateUnavailable)?;
    let new_primary_rate_date = target
        .rate_date
        .ok_or(DbError::PrimaryCurrencyRateUnavailable)?;

    let mut rebased_currencies = Vec::with_capacity(currencies.len());
    for currency in &currencies {
        if currency.code == code {
            continue;
        }
        let Some(old_rate) = currency
            .rate_to_primary
            .or_else(|| currency.is_primary.then_some(Decimal::ONE))
        else {
            rebased_currencies.push((currency.code.as_str(), None, None));
            continue;
        };
        let rate = rebase_exchange_rate(old_rate, new_primary_rate)?;
        let rate_date = currency.rate_date.map_or(new_primary_rate_date, |date| {
            date.min(new_primary_rate_date)
        });
        rebased_currencies.push((currency.code.as_str(), Some(rate), Some(rate_date)));
    }

    for (currency_code, rate, rate_date) in rebased_currencies {
        let changed = transaction.execute(
            "UPDATE currencies
             SET is_primary = 0, rate_to_primary = ?1, rate_date = ?2
             WHERE code = ?3",
            params![
                rate.map(canonical_amount),
                rate_date.map(|date| date.format("%Y-%m-%d").to_string()),
                currency_code
            ],
        )?;
        if changed != 1 {
            return Err(DbError::CurrencyNotFound);
        }
    }
    let changed = transaction.execute(
        "UPDATE currencies
         SET is_primary = 1, rate_to_primary = NULL, rate_date = NULL
         WHERE code = ?1",
        [code],
    )?;
    if changed != 1 {
        return Err(DbError::CurrencyNotFound);
    }
    transaction.commit()?;
    Ok(())
}

/// Returns transactions of one type, optionally filtered by inclusive dates, category, currency, and text.
pub fn list_transactions(
    connection: &Connection,
    kind: TransactionKind,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
    category_ids: Option<Vec<i64>>,
    currency: Option<Currency>,
    search: &str,
) -> Result<Vec<FinancialTransaction>, DbError> {
    list_transactions_filtered(
        connection,
        kind,
        from,
        to,
        category_ids,
        currency,
        search,
        None,
        PaymentDocumentFilter::All,
    )
}

/// Returns transactions filtered by the existing criteria and their payment card or bank.
#[expect(
    clippy::too_many_arguments,
    reason = "Extends the established transaction-list filters without changing the existing API"
)]
pub fn list_transactions_filtered(
    connection: &Connection,
    kind: TransactionKind,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
    category_ids: Option<Vec<i64>>,
    currency: Option<Currency>,
    search: &str,
    bank_id: Option<i64>,
    payment_document_filter: PaymentDocumentFilter,
) -> Result<Vec<FinancialTransaction>, DbError> {
    list_transactions_filtered_by_place(
        connection,
        kind,
        from,
        to,
        category_ids,
        currency,
        search,
        bank_id,
        payment_document_filter,
        None,
    )
}

/// Returns transactions filtered by the existing criteria and, for expenses, their place.
#[expect(
    clippy::too_many_arguments,
    reason = "Extends the established transaction-list filters without changing the existing API"
)]
pub fn list_transactions_filtered_by_place(
    connection: &Connection,
    kind: TransactionKind,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
    category_ids: Option<Vec<i64>>,
    currency: Option<Currency>,
    search: &str,
    bank_id: Option<i64>,
    payment_document_filter: PaymentDocumentFilter,
    expense_place_id: Option<i64>,
) -> Result<Vec<FinancialTransaction>, DbError> {
    list_transactions_filtered_by_regular(
        connection,
        kind,
        from,
        to,
        category_ids,
        currency,
        search,
        bank_id,
        payment_document_filter,
        expense_place_id,
        RegularExpenseFilter::All,
    )
}

/// Returns transactions filtered by the existing criteria, their place, and the regular flag.
#[expect(
    clippy::too_many_arguments,
    reason = "Extends the established transaction-list filters without changing the existing API"
)]
pub fn list_transactions_filtered_by_regular(
    connection: &Connection,
    kind: TransactionKind,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
    category_ids: Option<Vec<i64>>,
    currency: Option<Currency>,
    search: &str,
    bank_id: Option<i64>,
    payment_document_filter: PaymentDocumentFilter,
    expense_place_id: Option<i64>,
    regular_filter: RegularExpenseFilter,
) -> Result<Vec<FinancialTransaction>, DbError> {
    let (table, categories) = transaction_tables(kind);
    let (card_column, rate_effect_column, balance_applied_column) = match kind {
        TransactionKind::Income => ("t.payment_document_id", "0", "0"),
        TransactionKind::Expense => (
            "t.payment_document_id",
            "t.affects_deposit_rate",
            "t.payment_document_balance_applied",
        ),
    };
    let (place_id_column, place_name_column, place_join, _place_filter) = match kind {
        TransactionKind::Income => ("NULL", "NULL", "", "AND ?7 IS NULL"),
        TransactionKind::Expense => (
            "t.expense_place_id",
            "expense_places.name",
            "LEFT JOIN expense_places ON expense_places.id = t.expense_place_id",
            "AND (?7 IS NULL OR t.expense_place_id = ?7)",
        ),
    };
    let cat_count = category_ids.as_ref().map_or(0, Vec::len);
    let category_filter = match &category_ids {
        None => "1=1".to_owned(),
        Some(ids) if ids.is_empty() => "1=1".to_owned(),
        Some(ids) => {
            let placeholders: Vec<String> = (3..=2 + ids.len()).map(|i| format!("?{i}")).collect();
            format!("t.category_id IN ({})", placeholders.join(", "))
        }
    };
    let currency_param = 3 + cat_count;
    let bank_param = currency_param + 1;
    let card_param = bank_param + 1;
    // Плейсхолдер карты добавляется в SQL только для фильтра по конкретной карте.
    let place_param = match payment_document_filter {
        PaymentDocumentFilter::Card(_) => card_param + 1,
        _ => card_param,
    };
    let regular_param = place_param + 1;
    let (regular_column, regular_filter_sql) = match (kind, regular_filter) {
        (TransactionKind::Expense, RegularExpenseFilter::Regular) => {
            ("c.is_regular", format!("c.is_regular = ?{regular_param}"))
        }
        (TransactionKind::Expense, RegularExpenseFilter::NotRegular) => {
            ("c.is_regular", format!("c.is_regular = ?{regular_param}"))
        }
        (TransactionKind::Expense, RegularExpenseFilter::All) => ("c.is_regular", "1=1".to_owned()),
        (TransactionKind::Income, _) => ("0", "1=1".to_owned()),
    };
    let regular_flag = match regular_filter {
        RegularExpenseFilter::Regular => Some(true),
        RegularExpenseFilter::NotRegular => Some(false),
        RegularExpenseFilter::All => None,
    };
    let place_filter_sql = match kind {
        TransactionKind::Income => "1=1".to_owned(),
        TransactionKind::Expense => {
            format!("(?{place_param} IS NULL OR t.expense_place_id = ?{place_param})")
        }
    };
    let card_filter_sql = match payment_document_filter {
        PaymentDocumentFilter::All => "1=1".to_owned(),
        PaymentDocumentFilter::WithoutCard => "t.payment_document_id IS NULL".to_owned(),
        PaymentDocumentFilter::Card(_) => format!("t.payment_document_id = ?{card_param}"),
    };
    let sql = format!(
        "SELECT t.id, t.date, t.category_id, c.name, t.amount, t.currency, t.comment,
                {place_id_column}, {place_name_column}, {card_column},
                {rate_effect_column}, {balance_applied_column}, {regular_column}
         FROM {table} t JOIN {categories} c ON c.id = t.category_id
         {place_join}
         WHERE (?1 IS NULL OR t.date >= ?1)
           AND (?2 IS NULL OR t.date <= ?2)
           AND ({category_filter})
           AND (?{currency_param} IS NULL OR t.currency = ?{currency_param})
           AND (?{bank_param} IS NULL OR EXISTS (
               SELECT 1 FROM payment_documents AS document
               WHERE document.id = t.payment_document_id AND document.bank_id = ?{bank_param}
           ))
           AND ({card_filter_sql})
           AND ({place_filter_sql})
           AND ({regular_filter_sql})
         ORDER BY t.date DESC, t.id DESC"
    );
    let from_str = from.map(|date| date.format("%Y-%m-%d").to_string());
    let to_str = to.map(|date| date.format("%Y-%m-%d").to_string());
    let currency_str = currency.map(Currency::code);
    let payment_document_id = payment_document_filter.card_id();
    let mut params: Vec<&dyn rusqlite::types::ToSql> = vec![&from_str, &to_str];
    if let Some(ids) = &category_ids {
        for id in ids {
            params.push(id);
        }
    }
    params.push(&currency_str);
    params.push(&bank_id);
    if let PaymentDocumentFilter::Card(_) = payment_document_filter {
        params.push(&payment_document_id);
    }
    if matches!(kind, TransactionKind::Expense) {
        params.push(&expense_place_id);
        if regular_filter.is_active() {
            params.push(&regular_flag);
        }
    }
    let mut statement = connection.prepare(&sql)?;
    let transactions = statement
        .query_map(params.as_slice(), |row| {
            let date_text = row.get::<_, String>(1)?;
            let date = NaiveDate::parse_from_str(&date_text, "%Y-%m-%d").map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(1, Type::Text, Box::new(error))
            })?;
            let amount_text = row.get::<_, String>(4)?;
            let amount = Decimal::from_str(&amount_text).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(4, Type::Text, Box::new(error))
            })?;
            let currency_text = row.get::<_, String>(5)?;
            let currency = Currency::from_str(&currency_text).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(5, Type::Text, Box::new(error))
            })?;
            Ok(FinancialTransaction {
                id: row.get(0)?,
                date,
                category_id: row.get(2)?,
                category_name: row.get(3)?,
                is_regular: row.get(12)?,
                amount,
                currency,
                comment: row.get(6)?,
                expense_place_id: row.get(7)?,
                expense_place_name: row.get(8)?,
                payment_document_id: row.get(9)?,
                affects_deposit_rate: row.get(10)?,
                payment_document_balance_applied: row.get(11)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    let search = search.trim().to_lowercase();
    if search.is_empty() {
        Ok(transactions)
    } else {
        Ok(transactions
            .into_iter()
            .filter(|transaction| {
                transaction.comment.to_lowercase().contains(&search)
                    || transaction.category_name.to_lowercase().contains(&search)
            })
            .collect())
    }
}

/// Returns unique non-empty comments from income and expense transactions.
pub fn list_transaction_comments(connection: &Connection) -> Result<Vec<String>, DbError> {
    let mut statement = connection.prepare(
        "SELECT comment FROM incomes WHERE trim(comment) <> ''
         UNION
         SELECT comment FROM expenses WHERE trim(comment) <> ''
         ORDER BY comment COLLATE NOCASE",
    )?;
    let comments = statement
        .query_map([], |row| row.get(0))?
        .collect::<Result<Vec<String>, _>>()?;
    Ok(comments)
}

/// Reads income and expense amounts for an inclusive date range, without category or text filters.
pub fn list_transaction_amounts(
    connection: &Connection,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
) -> Result<Vec<TransactionAmount>, DbError> {
    if matches!((from, to), (Some(from), Some(to)) if from > to) {
        return Err(DbError::InvalidTransactionDateRange);
    }

    let from = from.map(|date| date.format("%Y-%m-%d").to_string());
    let to = to.map(|date| date.format("%Y-%m-%d").to_string());
    let mut statement = connection.prepare(
        "SELECT kind, amount, currency
         FROM (
             SELECT 'income' AS kind, amount, currency, date FROM incomes
             UNION ALL
             SELECT 'expense' AS kind, amount, currency, date FROM expenses
         )
         WHERE (?1 IS NULL OR date >= ?1)
           AND (?2 IS NULL OR date <= ?2)",
    )?;
    let transactions = statement
        .query_map(params![from, to], |row| {
            let kind_text = row.get::<_, String>(0)?;
            let kind = match kind_text.as_str() {
                "income" => TransactionKind::Income,
                "expense" => TransactionKind::Expense,
                _ => {
                    return Err(rusqlite::Error::FromSqlConversionFailure(
                        0,
                        Type::Text,
                        Box::new(std::io::Error::other("Неизвестный тип финансовой операции")),
                    ));
                }
            };
            let amount_text = row.get::<_, String>(1)?;
            let amount = Decimal::from_str(&amount_text).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(1, Type::Text, Box::new(error))
            })?;
            let currency_text = row.get::<_, String>(2)?;
            let currency = Currency::from_str(&currency_text).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(2, Type::Text, Box::new(error))
            })?;
            Ok(TransactionAmount {
                kind,
                amount,
                currency,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    Ok(transactions)
}

/// Reads report transactions through a read-only connection and one snapshot transaction.
pub fn load_analysis_transactions(
    database_path: &Path,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
    kind_filter: Option<TransactionKind>,
) -> Result<Vec<AnalysisTransaction>, DbError> {
    Ok(load_dated_analysis_transactions_with_filters(
        database_path,
        from,
        to,
        kind_filter,
        None,
        None,
    )?
    .into_iter()
    .map(|entry| entry.transaction)
    .collect())
}

/// Reads report transactions filtered independently by income and expense category.
pub fn load_analysis_transactions_by_category(
    database_path: &Path,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
    income_category_id: Option<i64>,
    expense_category_id: Option<i64>,
) -> Result<Vec<AnalysisTransaction>, DbError> {
    Ok(load_dated_analysis_transactions_by_category(
        database_path,
        from,
        to,
        income_category_id,
        expense_category_id,
    )?
    .into_iter()
    .map(|entry| entry.transaction)
    .collect())
}

/// Same filters as [`load_analysis_transactions_by_category`], retaining dates
/// for comparison buckets, dynamics, and monthly forecasts.
pub fn load_dated_analysis_transactions_by_category(
    database_path: &Path,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
    income_category_id: Option<i64>,
    expense_category_id: Option<i64>,
) -> Result<Vec<DatedAnalysisTransaction>, DbError> {
    load_dated_analysis_transactions_with_filters(
        database_path,
        from,
        to,
        None,
        income_category_id,
        expense_category_id,
    )
}

fn load_dated_analysis_transactions_with_filters(
    database_path: &Path,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
    kind_filter: Option<TransactionKind>,
    income_category_id: Option<i64>,
    expense_category_id: Option<i64>,
) -> Result<Vec<DatedAnalysisTransaction>, DbError> {
    if matches!((from, to), (Some(from), Some(to)) if from > to) {
        return Err(DbError::InvalidAnalysisDateRange);
    }

    let mut connection =
        Connection::open_with_flags(database_path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    connection.busy_timeout(Duration::from_secs(5))?;
    connection.execute_batch("PRAGMA foreign_keys = ON;")?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
    let from = from.map(|date| date.format("%Y-%m-%d").to_string());
    let to = to.map(|date| date.format("%Y-%m-%d").to_string());
    let mut entries = Vec::new();

    for kind in [TransactionKind::Income, TransactionKind::Expense] {
        if kind_filter.is_some_and(|filter| filter != kind) {
            continue;
        }

        let (table, categories) = transaction_tables(kind);
        let regular_expression = match kind {
            TransactionKind::Income => "0",
            TransactionKind::Expense => "c.is_regular",
        };
        let category_id_filter = match kind {
            TransactionKind::Income => income_category_id,
            TransactionKind::Expense => expense_category_id,
        };
        let sql = format!(
            "WITH RECURSIVE selected_categories(id) AS (
                 SELECT id FROM {categories} WHERE id = ?3
                 UNION
                 SELECT child.id
                 FROM {categories} child
                 JOIN selected_categories parent ON child.parent_id = parent.id
             )
             SELECT t.date, t.category_id, c.name, t.amount, t.currency, {regular_expression}
             FROM {table} t JOIN {categories} c ON c.id = t.category_id
             WHERE (?1 IS NULL OR t.date >= ?1)
               AND (?2 IS NULL OR t.date <= ?2)
               AND (?3 IS NULL OR t.category_id IN (SELECT id FROM selected_categories))
             ORDER BY t.date, t.id"
        );
        let mut statement = transaction.prepare(&sql)?;
        let rows = statement.query_map(params![from, to, category_id_filter], |row| {
            let date_text = row.get::<_, String>(0)?;
            let date = NaiveDate::parse_from_str(&date_text, "%Y-%m-%d").map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(0, Type::Text, Box::new(error))
            })?;
            let amount_text = row.get::<_, String>(3)?;
            let amount = Decimal::from_str(&amount_text).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(3, Type::Text, Box::new(error))
            })?;
            let currency_text = row.get::<_, String>(4)?;
            let currency = Currency::from_str(&currency_text).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(4, Type::Text, Box::new(error))
            })?;
            Ok(DatedAnalysisTransaction {
                date,
                transaction: AnalysisTransaction {
                    kind,
                    category_id: row.get(1)?,
                    category_name: row.get(2)?,
                    amount,
                    currency,
                    is_regular: kind == TransactionKind::Expense && row.get::<_, bool>(5)?,
                },
            })
        })?;
        entries.extend(rows.collect::<Result<Vec<_>, _>>()?);
    }

    transaction.commit()?;
    Ok(entries)
}

/// Reads one detailed analytics slice from a single read-only SQLite snapshot.
///
/// Transaction slices reuse the same filters as the income/expense pages. The
/// deposit slice reads only the transfer journal: incoming transfers to a
/// savings account for income and outgoing transfers from it for expenses.
/// It does not read interest payouts, card-link settings, or account balances.
pub fn load_analysis_slice_report(
    database_path: &Path,
    query: &AnalysisSliceQuery,
) -> Result<AnalysisSliceReport, DbError> {
    if matches!((query.from, query.to), (Some(from), Some(to)) if from > to) {
        return Err(DbError::InvalidAnalysisDateRange);
    }

    let mut connection =
        Connection::open_with_flags(database_path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    connection.busy_timeout(Duration::from_secs(5))?;
    connection.execute_batch("PRAGMA foreign_keys = ON;")?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
    let items = if query.slice == AnalysisSlice::Deposits {
        load_deposit_analysis_items(&transaction, query)?
    } else {
        load_transaction_analysis_items(&transaction, query)?
    };
    let mut report = summarize_analysis_slice(&items)?;
    if query.kind == TransactionKind::Expense && query.slice != AnalysisSlice::Deposits {
        let mut regular_query = query.clone();
        regular_query.regular_filter = finance_core::RegularExpenseFilter::Regular;
        let regular_items = load_transaction_analysis_items(&transaction, &regular_query)?;
        report.regular_totals = summarize_analysis_slice(&regular_items)?.totals;
    }
    transaction.commit()?;
    Ok(report)
}

fn load_transaction_analysis_items(
    connection: &Connection,
    query: &AnalysisSliceQuery,
) -> Result<Vec<AnalysisSliceItem>, DbError> {
    let transactions = list_transactions_filtered_by_regular(
        connection,
        query.kind,
        query.from,
        query.to,
        query.category_ids.clone(),
        query.currency,
        &query.search,
        query.bank_id,
        query.payment_document_filter,
        query.expense_place_id,
        query.regular_filter,
    )?;
    let cards = list_payment_documents(connection, None, None, None)?;

    Ok(transactions
        .into_iter()
        .map(|transaction| {
            let (group_id, group_name) = match query.slice {
                AnalysisSlice::Overall => {
                    (transaction.category_id, transaction.category_name.clone())
                }
                AnalysisSlice::Cards => match transaction.payment_document_id {
                    None => (ANALYSIS_UNSPECIFIED_GROUP_ID, "Не указано".to_owned()),
                    Some(card_id) => (
                        card_id,
                        cards
                            .iter()
                            .find(|card| card.id == card_id)
                            .and_then(|card| {
                                card.name
                                    .as_deref()
                                    .map(str::trim)
                                    .filter(|name| !name.is_empty())
                                    .map(str::to_owned)
                            })
                            .unwrap_or_else(|| format!("Карта №{card_id}")),
                    ),
                },
                AnalysisSlice::Banks => match transaction.payment_document_id {
                    None => (ANALYSIS_UNSPECIFIED_GROUP_ID, "Не указано".to_owned()),
                    Some(card_id) => cards.iter().find(|card| card.id == card_id).map_or(
                        (ANALYSIS_UNSPECIFIED_GROUP_ID, "Не указано".to_owned()),
                        |card| (card.bank_id, card.bank_name.clone()),
                    ),
                },
                AnalysisSlice::Places => transaction.expense_place_id.map_or(
                    (ANALYSIS_UNSPECIFIED_GROUP_ID, "Не указано".to_owned()),
                    |place_id| {
                        (
                            place_id,
                            transaction.expense_place_name.clone().unwrap_or_default(),
                        )
                    },
                ),
                AnalysisSlice::Currency => (
                    match transaction.currency {
                        Currency::Rub => 1,
                        Currency::Usd => 2,
                    },
                    transaction.currency.code().to_owned(),
                ),
                AnalysisSlice::Deposits => unreachable!("deposit slice is read from transfers"),
            };
            AnalysisSliceItem {
                group_id,
                group_name,
                currency: transaction.currency,
                amount: transaction.amount,
            }
        })
        .collect())
}

fn load_deposit_analysis_items(
    connection: &Connection,
    query: &AnalysisSliceQuery,
) -> Result<Vec<AnalysisSliceItem>, DbError> {
    let transfers = list_transfers_filtered(
        connection,
        query.from,
        query.to,
        None,
        None,
        None,
        query.currency,
        &query.search,
    )?;
    let savings = list_savings(connection, None, None, "")?;

    Ok(transfers
        .into_iter()
        .filter_map(|transfer| {
            let (deposit, opposite) = match query.kind {
                TransactionKind::Income => (transfer.destination, transfer.source),
                TransactionKind::Expense => (transfer.source, transfer.destination),
            };
            let savings_id = deposit.savings_id()?;
            let account = savings.iter().find(|account| account.id == savings_id)?;
            if query
                .bank_id
                .is_some_and(|bank_id| bank_id != account.bank_id)
            {
                return None;
            }
            let card_matches = match query.payment_document_filter {
                PaymentDocumentFilter::All => true,
                PaymentDocumentFilter::WithoutCard => {
                    !matches!(opposite, TransferEndpoint::Card(_))
                }
                PaymentDocumentFilter::Card(card_id) => opposite == TransferEndpoint::Card(card_id),
            };
            card_matches.then(|| AnalysisSliceItem {
                group_id: account.id,
                group_name: account.title.clone(),
                currency: transfer.currency,
                amount: transfer.amount,
            })
        })
        .collect())
}

// The existing UI and repository callers pass these fields independently.
#[expect(
    clippy::too_many_arguments,
    reason = "Preserve the established transaction API"
)]
pub fn save_transaction(
    connection: &Connection,
    kind: TransactionKind,
    id: Option<i64>,
    date: NaiveDate,
    category_id: i64,
    amount: Decimal,
    currency: Currency,
    comment: &str,
) -> Result<i64, DbError> {
    let (card, affects_deposit_rate) = match (kind, id) {
        (TransactionKind::Income, Some(id)) => (
            connection.query_row(
                "SELECT payment_document_id FROM incomes WHERE id = ?1",
                [id],
                |row| row.get(0),
            )?,
            false,
        ),
        (TransactionKind::Expense, Some(id)) => connection.query_row(
            "SELECT payment_document_id, affects_deposit_rate FROM expenses WHERE id = ?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?,
        (_, None) => (None, false),
    };
    save_transaction_with_card_and_rate_effect(
        connection,
        kind,
        id,
        date,
        category_id,
        amount,
        currency,
        comment,
        card,
        affects_deposit_rate,
    )
}

/// Saves a transaction with an optional payment document; rate-counted expenses require a qualifying card.
#[expect(
    clippy::too_many_arguments,
    reason = "Matches the existing transaction API"
)]
pub fn save_transaction_with_card(
    connection: &Connection,
    kind: TransactionKind,
    id: Option<i64>,
    date: NaiveDate,
    category_id: i64,
    amount: Decimal,
    currency: Currency,
    comment: &str,
    payment_document_id: Option<i64>,
) -> Result<i64, DbError> {
    save_transaction_with_card_and_rate_effect(
        connection,
        kind,
        id,
        date,
        category_id,
        amount,
        currency,
        comment,
        payment_document_id,
        false,
    )
}

/// Saves a transaction with its optional card and whether an expense counts toward deposit-rate conditions.
#[expect(
    clippy::too_many_arguments,
    reason = "Matches the established transaction API while adding the expense rate flag"
)]
pub fn save_transaction_with_card_and_rate_effect(
    connection: &Connection,
    kind: TransactionKind,
    id: Option<i64>,
    date: NaiveDate,
    category_id: i64,
    amount: Decimal,
    currency: Currency,
    comment: &str,
    payment_document_id: Option<i64>,
    affects_deposit_rate: bool,
) -> Result<i64, DbError> {
    save_transaction_impl(
        connection,
        kind,
        id,
        date,
        category_id,
        amount,
        currency,
        comment,
        payment_document_id,
        affects_deposit_rate,
        None,
    )
}

/// Saves a transaction with an optional expense place, card, and deposit-rate effect.
#[expect(
    clippy::too_many_arguments,
    reason = "Extends the established transaction API with an optional expense place"
)]
pub fn save_transaction_with_card_and_rate_effect_and_place(
    connection: &Connection,
    kind: TransactionKind,
    id: Option<i64>,
    date: NaiveDate,
    category_id: i64,
    amount: Decimal,
    currency: Currency,
    comment: &str,
    payment_document_id: Option<i64>,
    affects_deposit_rate: bool,
    expense_place_id: Option<i64>,
) -> Result<i64, DbError> {
    save_transaction_impl(
        connection,
        kind,
        id,
        date,
        category_id,
        amount,
        currency,
        comment,
        payment_document_id,
        affects_deposit_rate,
        Some(expense_place_id),
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "Shared implementation of transaction APIs"
)]
fn save_transaction_impl(
    connection: &Connection,
    kind: TransactionKind,
    id: Option<i64>,
    date: NaiveDate,
    category_id: i64,
    amount: Decimal,
    currency: Currency,
    comment: &str,
    payment_document_id: Option<i64>,
    affects_deposit_rate: bool,
    place_update: Option<Option<i64>>,
) -> Result<i64, DbError> {
    let transaction =
        rusqlite::Transaction::new_unchecked(connection, TransactionBehavior::Immediate)?;
    let saved_id = save_transaction_in_transaction(
        &transaction,
        kind,
        id,
        date,
        category_id,
        amount,
        currency,
        comment,
        payment_document_id,
        affects_deposit_rate,
        place_update,
    )?;
    transaction.commit()?;
    Ok(saved_id)
}

#[expect(
    clippy::too_many_arguments,
    reason = "Shared implementation of transaction APIs"
)]
fn save_transaction_in_transaction(
    transaction: &Connection,
    kind: TransactionKind,
    id: Option<i64>,
    date: NaiveDate,
    category_id: i64,
    amount: Decimal,
    currency: Currency,
    comment: &str,
    payment_document_id: Option<i64>,
    affects_deposit_rate: bool,
    place_update: Option<Option<i64>>,
) -> Result<i64, DbError> {
    if amount <= Decimal::ZERO {
        return Err(DbError::InvalidAmount);
    }
    if kind == TransactionKind::Income && place_update.flatten().is_some() {
        return Err(DbError::ExpensePlaceUnavailable);
    }
    if kind == TransactionKind::Income && affects_deposit_rate {
        return Err(DbError::ExpenseCardUnavailable);
    }
    if kind == TransactionKind::Expense && affects_deposit_rate && payment_document_id.is_none() {
        return Err(DbError::ExpenseCardUnavailable);
    }
    let (table, categories) = transaction_tables(kind);
    let expense_place_id = match (place_update, kind, id) {
        (Some(place_id), _, _) => place_id,
        (None, TransactionKind::Expense, Some(id)) => transaction.query_row(
            "SELECT expense_place_id FROM expenses WHERE id = ?1",
            [id],
            |row| row.get::<_, Option<i64>>(0),
        )?,
        _ => None,
    };
    if let Some(place_id) = expense_place_id {
        let place_exists = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM expense_places WHERE id = ?1)",
            [place_id],
            |row| row.get::<_, bool>(0),
        )?;
        if !place_exists {
            return Err(DbError::ExpensePlaceUnavailable);
        }
    }
    let current_category = id
        .map(|id| {
            transaction
                .query_row(
                    &format!("SELECT category_id FROM {table} WHERE id = ?1"),
                    [id],
                    |row| row.get::<_, i64>(0),
                )
                .optional()
        })
        .transpose()?
        .flatten();
    let category_is_active = transaction
        .query_row(
            &format!("SELECT is_active FROM {categories} WHERE id = ?1"),
            [category_id],
            |row| row.get::<_, bool>(0),
        )
        .optional()?
        .unwrap_or(false);
    if !category_is_active && current_category != Some(category_id) {
        return Err(DbError::CategoryUnavailable);
    }

    let old_credit = if kind == TransactionKind::Income {
        match id {
            Some(id) => {
                let (card, old_amount): (Option<i64>, String) = transaction.query_row(
                    "SELECT payment_document_id, amount FROM incomes WHERE id = ?1",
                    [id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?;
                card.map(|card| parse_decimal_text(old_amount, 1).map(|amount| (card, amount)))
                    .transpose()?
            }
            None => None,
        }
    } else {
        None
    };
    let old_debit_expense = if kind == TransactionKind::Expense {
        match id {
            Some(id) => {
                let (card, old_amount, balance_applied): (Option<i64>, String, bool) = transaction
                    .query_row(
                        "SELECT payment_document_id, amount, payment_document_balance_applied
                         FROM expenses WHERE id = ?1",
                        [id],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                    )?;
                Some((card, parse_decimal_text(old_amount, 1)?, balance_applied))
            }
            None => None,
        }
    } else {
        None
    };
    let mut payment_document_is_debit = false;
    if let Some(card_id) = payment_document_id {
        let is_debit = match kind {
            TransactionKind::Income => transaction
                .query_row(
                    "SELECT card_type = 'debit' FROM payment_documents
                     WHERE id = ?1 AND card_type = 'debit' AND currency = ?2",
                    params![card_id, currency.code()],
                    |row| row.get::<_, bool>(0),
                )
                .optional()?,
            TransactionKind::Expense => transaction
                .query_row(
                    "SELECT card_type = 'debit' FROM payment_documents
                     WHERE id = ?1 AND currency = ?2
                       AND (?3 = 0 OR affects_deposit_rate = 1)",
                    params![card_id, currency.code(), affects_deposit_rate],
                    |row| row.get::<_, bool>(0),
                )
                .optional()?,
        };
        payment_document_is_debit = is_debit.ok_or(match kind {
            TransactionKind::Income => DbError::IncomeCardUnavailable,
            TransactionKind::Expense => DbError::ExpenseCardUnavailable,
        })?;
    }
    if kind == TransactionKind::Income {
        if let Some((old_card, old_amount)) = old_credit {
            if Some(old_card) == payment_document_id {
                let delta = amount
                    .checked_sub(old_amount)
                    .ok_or(DbError::CardBalanceOverflow)?;
                if delta.checked_add(old_amount) != Some(amount)
                    || amount.checked_sub(delta) != Some(old_amount)
                {
                    return Err(DbError::CardBalanceOverflow);
                }
                adjust_card_balance(transaction, old_card, delta)?;
            } else {
                adjust_card_balance(transaction, old_card, -old_amount)?;
                if let Some(new_card) = payment_document_id {
                    adjust_card_balance(transaction, new_card, amount)?;
                }
            }
        } else if let Some(new_card) = payment_document_id {
            adjust_card_balance(transaction, new_card, amount)?;
        }
    } else {
        match old_debit_expense {
            Some((Some(old_card), old_amount, true)) => {
                if Some(old_card) == payment_document_id && payment_document_is_debit {
                    let delta = old_amount
                        .checked_sub(amount)
                        .ok_or(DbError::CardBalanceOverflow)?;
                    if delta.checked_add(amount) != Some(old_amount)
                        || old_amount.checked_sub(delta) != Some(amount)
                    {
                        return Err(DbError::CardBalanceOverflow);
                    }
                    adjust_card_balance(transaction, old_card, delta)?;
                } else {
                    adjust_card_balance(transaction, old_card, old_amount)?;
                    if payment_document_is_debit {
                        let debit = Decimal::ZERO
                            .checked_sub(amount)
                            .ok_or(DbError::CardBalanceOverflow)?;
                        adjust_card_balance(
                            transaction,
                            payment_document_id.ok_or(DbError::ExpenseCardUnavailable)?,
                            debit,
                        )?;
                    }
                }
            }
            Some((None, _, true)) => return Err(DbError::ExpenseCardUnavailable),
            Some((_, _, false)) | None if payment_document_is_debit => {
                let debit = Decimal::ZERO
                    .checked_sub(amount)
                    .ok_or(DbError::CardBalanceOverflow)?;
                adjust_card_balance(
                    transaction,
                    payment_document_id.ok_or(DbError::ExpenseCardUnavailable)?,
                    debit,
                )?;
            }
            Some((_, _, false)) | None => {}
        }
    }
    let amount = canonical_amount(amount);
    let date = date.format("%Y-%m-%d").to_string();
    let saved_id = if let Some(id) = id {
        let changed = if kind == TransactionKind::Income {
            transaction.execute(
                "UPDATE incomes SET date = ?1, category_id = ?2, amount = ?3,
                 currency = ?4, comment = ?5, payment_document_id = ?6 WHERE id = ?7",
                params![
                    date,
                    category_id,
                    amount,
                    currency.code(),
                    comment,
                    payment_document_id,
                    id
                ],
            )?
        } else {
            transaction.execute(
                &format!(
                    "UPDATE {table} SET date = ?1, category_id = ?2, amount = ?3,
                 currency = ?4, comment = ?5, payment_document_id = ?6,
                 affects_deposit_rate = ?7, payment_document_balance_applied = ?8,
                 expense_place_id = ?9 WHERE id = ?10"
                ),
                params![
                    date,
                    category_id,
                    amount,
                    currency.code(),
                    comment,
                    payment_document_id,
                    affects_deposit_rate,
                    payment_document_is_debit,
                    expense_place_id,
                    id
                ],
            )?
        };
        if changed == 0 {
            return Err(rusqlite::Error::QueryReturnedNoRows.into());
        }
        id
    } else {
        if kind == TransactionKind::Income {
            transaction.execute(
                "INSERT INTO incomes (date, category_id, amount, currency, comment)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![date, category_id, amount, currency.code(), comment],
            )?;
        } else {
            transaction.execute(
                "INSERT INTO expenses (
                    date, category_id, amount, currency, comment,
                    payment_document_id, affects_deposit_rate, payment_document_balance_applied,
                    expense_place_id
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    date,
                    category_id,
                    amount,
                    currency.code(),
                    comment,
                    payment_document_id,
                    affects_deposit_rate,
                    payment_document_is_debit,
                    expense_place_id
                ],
            )?;
        }
        transaction.last_insert_rowid()
    };
    if kind == TransactionKind::Income && id.is_none() {
        transaction.execute(
            "UPDATE incomes SET payment_document_id = ?1 WHERE id = ?2",
            params![payment_document_id, saved_id],
        )?;
    }
    Ok(saved_id)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NextPaymentExpense {
    pub date: NaiveDate,
    pub category_id: i64,
    pub amount: Decimal,
    pub currency: Currency,
    pub comment: String,
    pub payment_document_id: Option<i64>,
    pub expense_place_id: Option<i64>,
    pub affects_deposit_rate: bool,
}

/// Updates a credit-card payment and, optionally, records its expense atomically.
pub fn save_next_payment(
    connection: &Connection,
    payment_document_id: i64,
    due_date: NaiveDate,
    next_payment_amount: Option<Decimal>,
    expense: Option<NextPaymentExpense>,
) -> Result<Option<i64>, DbError> {
    if next_payment_amount.is_some_and(|amount| amount < Decimal::ZERO) {
        return Err(DbError::InvalidNextPaymentAmount);
    }

    let transaction =
        rusqlite::Transaction::new_unchecked(connection, TransactionBehavior::Immediate)?;
    let card_type: String = transaction.query_row(
        "SELECT card_type FROM payment_documents WHERE id = ?1",
        [payment_document_id],
        |row| row.get(0),
    )?;
    if card_type != PaymentCardType::Credit.code() {
        return Err(DbError::PaymentDocumentCreditOnly);
    }

    let next_payment_amount_text = next_payment_amount.map(canonical_amount);
    let changed = transaction.execute(
        "UPDATE payment_documents SET due_date = ?1, next_payment_amount = ?2 WHERE id = ?3",
        params![
            due_date.format("%Y-%m-%d").to_string(),
            next_payment_amount_text,
            payment_document_id
        ],
    )?;
    if changed == 0 {
        return Err(rusqlite::Error::QueryReturnedNoRows.into());
    }

    let expense_id = if let Some(expense) = expense {
        Some(save_transaction_in_transaction(
            &transaction,
            TransactionKind::Expense,
            None,
            expense.date,
            expense.category_id,
            expense.amount,
            expense.currency,
            &expense.comment,
            expense.payment_document_id,
            expense.affects_deposit_rate,
            Some(expense.expense_place_id),
        )?)
    } else {
        None
    };

    transaction.commit()?;
    Ok(expense_id)
}

fn adjust_card_balance(connection: &Connection, id: i64, delta: Decimal) -> Result<(), DbError> {
    let text: String = connection.query_row(
        "SELECT amount FROM payment_documents WHERE id = ?1",
        [id],
        |row| row.get(0),
    )?;
    let balance = parse_decimal_text(text, 0)?;
    let updated = balance
        .checked_add(delta)
        .ok_or(DbError::CardBalanceOverflow)?;
    if updated.checked_sub(delta) != Some(balance) || updated.checked_sub(balance) != Some(delta) {
        return Err(DbError::CardBalanceOverflow);
    }
    if updated < Decimal::ZERO {
        return Err(DbError::InsufficientCardBalance);
    }
    connection.execute(
        "UPDATE payment_documents SET amount = ?1 WHERE id = ?2",
        params![canonical_amount(updated), id],
    )?;
    Ok(())
}

/// Deletes a transaction by its database identifier.
pub fn delete_transaction(
    connection: &Connection,
    kind: TransactionKind,
    id: i64,
) -> Result<(), DbError> {
    let transaction =
        rusqlite::Transaction::new_unchecked(connection, TransactionBehavior::Immediate)?;
    if kind == TransactionKind::Income {
        let (card, amount): (Option<i64>, String) = transaction.query_row(
            "SELECT payment_document_id, amount FROM incomes WHERE id = ?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        if let Some(card) = card {
            adjust_card_balance(&transaction, card, -parse_decimal_text(amount, 1)?)?;
        }
    } else {
        let (card, amount, balance_applied): (Option<i64>, String, bool) = transaction.query_row(
            "SELECT payment_document_id, amount, payment_document_balance_applied
                 FROM expenses WHERE id = ?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        if balance_applied {
            let card = card.ok_or(DbError::ExpenseCardUnavailable)?;
            adjust_card_balance(&transaction, card, parse_decimal_text(amount, 1)?)?;
        }
    }
    let (table, _) = transaction_tables(kind);
    let deleted = transaction.execute(&format!("DELETE FROM {table} WHERE id = ?1"), [id])?;
    if deleted == 0 {
        return Err(rusqlite::Error::QueryReturnedNoRows.into());
    }
    transaction.commit()?;
    Ok(())
}

/// Lists savings accounts with optional bank, activity, and case-insensitive text filters.
pub fn list_savings(
    connection: &Connection,
    bank_id: Option<i64>,
    is_active: Option<bool>,
    search: &str,
) -> Result<Vec<SavingsAccount>, DbError> {
    list_savings_filtered(connection, bank_id, is_active, None, search)
}

/// Lists savings accounts with optional bank, activity, currency, and text filters.
pub fn list_savings_filtered(
    connection: &Connection,
    bank_id: Option<i64>,
    is_active: Option<bool>,
    currency: Option<Currency>,
    search: &str,
) -> Result<Vec<SavingsAccount>, DbError> {
    let mut statement = connection.prepare(
        "SELECT s.id, s.bank_id, b.name, s.title, s.amount, s.base_rate,
                s.rate_after_threshold, s.threshold_amount, s.term_type, s.term_end_date,
                s.interest_destination, s.is_active, s.opened_date, s.interest_accrual_date,
                s.currency
         FROM savings s JOIN banks b ON b.id = s.bank_id
         WHERE (?1 IS NULL OR s.bank_id = ?1)
           AND (?2 IS NULL OR s.is_active = ?2)
           AND (?3 IS NULL OR s.currency = ?3)
         ORDER BY b.name COLLATE NOCASE, s.title COLLATE NOCASE, s.id",
    )?;
    let rows = statement.query_map(
        params![bank_id, is_active, currency.map(Currency::code)],
        |row| {
            let amount = parse_decimal_text(row.get(4)?, 4)?;
            let base_rate = parse_decimal_text(row.get(5)?, 5)?;
            let rate_after_threshold = row
                .get::<_, Option<String>>(6)?
                .map(|value| parse_decimal_text(value, 6))
                .transpose()?;
            let threshold_amount = row
                .get::<_, Option<String>>(7)?
                .map(|value| parse_decimal_text(value, 7))
                .transpose()?;
            let term_type_text = row.get::<_, String>(8)?;
            let term_type = term_type_text.parse::<SavingsTerm>().map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(8, Type::Text, Box::new(error))
            })?;
            let term_end_date = row
                .get::<_, Option<String>>(9)?
                .map(|value| {
                    NaiveDate::parse_from_str(&value, "%Y-%m-%d").map_err(|error| {
                        rusqlite::Error::FromSqlConversionFailure(9, Type::Text, Box::new(error))
                    })
                })
                .transpose()?;
            let interest_destination_text = row.get::<_, String>(10)?;
            let interest_destination = interest_destination_text
                .parse::<InterestDestination>()
                .map_err(|error| {
                    rusqlite::Error::FromSqlConversionFailure(10, Type::Text, Box::new(error))
                })?;
            let opened_date = row
                .get::<_, Option<String>>(12)?
                .map(|value| {
                    NaiveDate::parse_from_str(&value, "%Y-%m-%d").map_err(|error| {
                        rusqlite::Error::FromSqlConversionFailure(12, Type::Text, Box::new(error))
                    })
                })
                .transpose()?;
            let interest_accrual_date = row
                .get::<_, Option<String>>(13)?
                .map(|value| {
                    NaiveDate::parse_from_str(&value, "%Y-%m-%d").map_err(|error| {
                        rusqlite::Error::FromSqlConversionFailure(13, Type::Text, Box::new(error))
                    })
                })
                .transpose()?;

            Ok(SavingsAccount {
                id: row.get(0)?,
                bank_id: row.get(1)?,
                bank_name: row.get(2)?,
                title: row.get(3)?,
                amount,
                currency: row
                    .get::<_, Option<String>>(14)?
                    .map(|value| {
                        value.parse().map_err(|error| {
                            rusqlite::Error::FromSqlConversionFailure(
                                14,
                                Type::Text,
                                Box::new(error),
                            )
                        })
                    })
                    .transpose()?,
                base_rate,
                rate_after_threshold,
                threshold_amount,
                opened_date,
                interest_accrual_date,
                term_type,
                term_end_date,
                interest_destination,
                is_active: row.get(11)?,
            })
        },
    )?;
    let accounts = rows.collect::<Result<Vec<_>, _>>()?;
    let search = search.trim().to_lowercase();
    if search.is_empty() {
        Ok(accounts)
    } else {
        Ok(accounts
            .into_iter()
            .filter(|account| {
                account.title.to_lowercase().contains(&search)
                    || account.bank_name.to_lowercase().contains(&search)
            })
            .collect())
    }
}

/// Creates or updates a savings account after validating its domain fields and bank.
pub fn save_savings(
    connection: &Connection,
    id: Option<i64>,
    savings: &SavingsDetails,
) -> Result<i64, DbError> {
    savings.validate()?;
    let bank_exists = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM banks WHERE id = ?1)",
        [savings.bank_id],
        |row| row.get::<_, bool>(0),
    )?;
    if !bank_exists {
        return Err(DbError::SavingsBankUnavailable);
    }

    let amount = canonical_amount(savings.amount);
    let base_rate = canonical_amount(savings.base_rate);
    let rate_after_threshold = savings.rate_after_threshold.map(canonical_amount);
    let threshold_amount = savings.threshold_amount.map(canonical_amount);
    let term_end_date = savings
        .term_end_date
        .map(|date| date.format("%Y-%m-%d").to_string());
    let opened_date = savings
        .opened_date
        .map(|date| date.format("%Y-%m-%d").to_string());
    let interest_accrual_date = savings
        .interest_accrual_date
        .map(|date| date.format("%Y-%m-%d").to_string());
    let currency = savings.currency.map(Currency::code);
    if let Some(id) = id {
        let changed = connection.execute(
            "UPDATE savings
             SET bank_id = ?1, title = ?2, amount = ?3, base_rate = ?4,
                 rate_after_threshold = ?5, threshold_amount = ?6, term_type = ?7,
                 term_end_date = ?8, opened_date = ?9, interest_accrual_date = ?10,
                 interest_destination = ?11, is_active = ?12, currency = ?13
             WHERE id = ?14",
            params![
                savings.bank_id,
                savings.title.trim(),
                amount,
                base_rate,
                rate_after_threshold,
                threshold_amount,
                savings.term_type.code(),
                term_end_date,
                opened_date,
                interest_accrual_date,
                savings.interest_destination.code(),
                savings.is_active,
                currency,
                id
            ],
        )?;
        if changed == 0 {
            return Err(rusqlite::Error::QueryReturnedNoRows.into());
        }
        Ok(id)
    } else {
        connection.execute(
            "INSERT INTO savings (
                bank_id, title, amount, base_rate, rate_after_threshold, threshold_amount,
                term_type, term_end_date, opened_date, interest_accrual_date,
                interest_destination, is_active, currency
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                savings.bank_id,
                savings.title.trim(),
                amount,
                base_rate,
                rate_after_threshold,
                threshold_amount,
                savings.term_type.code(),
                term_end_date,
                opened_date,
                interest_accrual_date,
                savings.interest_destination.code(),
                savings.is_active,
                currency
            ],
        )?;
        Ok(connection.last_insert_rowid())
    }
}

/// Saves an edited savings account only if its balance still matches the opened form.
pub fn save_savings_if_balance_unchanged(
    connection: &Connection,
    id: i64,
    savings: &SavingsDetails,
    expected: Decimal,
) -> Result<i64, DbError> {
    let transaction =
        rusqlite::Transaction::new_unchecked(connection, TransactionBehavior::Immediate)?;
    let current: String =
        transaction.query_row("SELECT amount FROM savings WHERE id=?1", [id], |row| {
            row.get(0)
        })?;
    if parse_decimal_text(current, 0)? != expected {
        return Err(DbError::ConcurrentBalanceModification);
    }
    let result = save_savings(&transaction, Some(id), savings)?;
    transaction.commit()?;
    Ok(result)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SavingsInterestIncomeRecipient {
    WithoutCard,
    PaymentDocument(i64),
    Savings,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavingsInterestIncome {
    pub date: NaiveDate,
    pub category_id: i64,
    pub amount: Decimal,
    pub currency: Currency,
    pub comment: String,
    pub recipient: SavingsInterestIncomeRecipient,
}

/// Updates the interest accrual details and optionally records an income and top-up atomically.
pub fn save_savings_interest_accrual(
    connection: &Connection,
    savings_id: i64,
    accrual_date: Option<NaiveDate>,
    interest_destination: InterestDestination,
    income: Option<SavingsInterestIncome>,
) -> Result<Option<i64>, DbError> {
    let transaction =
        rusqlite::Transaction::new_unchecked(connection, TransactionBehavior::Immediate)?;
    let changed = transaction.execute(
        "UPDATE savings SET interest_accrual_date = ?1, interest_destination = ?2 WHERE id = ?3",
        params![
            accrual_date.map(|date| date.format("%Y-%m-%d").to_string()),
            interest_destination.code(),
            savings_id
        ],
    )?;
    if changed == 0 {
        return Err(rusqlite::Error::QueryReturnedNoRows.into());
    }

    let income_id = if let Some(income) = income {
        let payment_document_id = match income.recipient {
            SavingsInterestIncomeRecipient::WithoutCard
            | SavingsInterestIncomeRecipient::Savings => None,
            SavingsInterestIncomeRecipient::PaymentDocument(id) => Some(id),
        };
        let income_id = save_transaction_in_transaction(
            &transaction,
            TransactionKind::Income,
            None,
            income.date,
            income.category_id,
            income.amount,
            income.currency,
            &income.comment,
            payment_document_id,
            false,
            None,
        )?;

        if income.recipient == SavingsInterestIncomeRecipient::Savings {
            let transfer = TransferDetails {
                operation_date: income.date,
                operation_type: TransferOperationType::TopUp,
                source: TransferEndpoint::External,
                destination: TransferEndpoint::Savings(savings_id),
                amount: income.amount,
                currency: income.currency,
                comment: None,
            };
            save_transfer_in_transaction(&transaction, None, &transfer)?;
        }

        Some(income_id)
    } else {
        None
    };

    transaction.commit()?;
    Ok(income_id)
}

/// Deletes a savings account without cascading into other financial records.
pub fn delete_savings(connection: &Connection, id: i64) -> Result<(), DbError> {
    let deleted = connection.execute("DELETE FROM savings WHERE id = ?1", [id])?;
    if deleted == 0 {
        return Err(rusqlite::Error::QueryReturnedNoRows.into());
    }
    Ok(())
}

/// Lists payment documents filtered by bank, card type, and payment system.
pub fn list_payment_documents(
    connection: &Connection,
    bank_id: Option<i64>,
    card_type: Option<PaymentCardType>,
    payment_system: Option<PaymentSystem>,
) -> Result<Vec<PaymentDocument>, DbError> {
    list_payment_documents_filtered(connection, bank_id, card_type, payment_system, None)
}

/// Lists payment documents filtered by bank, card type, payment system, and currency.
pub fn list_payment_documents_filtered(
    connection: &Connection,
    bank_id: Option<i64>,
    card_type: Option<PaymentCardType>,
    payment_system: Option<PaymentSystem>,
    currency: Option<Currency>,
) -> Result<Vec<PaymentDocument>, DbError> {
    let mut statement = connection.prepare(
        "SELECT document.id, document.bank_id, bank.name, document.payment_system,
                document.card_type, document.amount, document.due_date,
                document.grace_period_days, document.next_payment_amount,
                document.affects_deposit_rate,
                document.min_monthly_spend, document.currency, document.name
         FROM payment_documents AS document
         JOIN banks AS bank ON bank.id = document.bank_id
         WHERE (?1 IS NULL OR document.bank_id = ?1)
           AND (?2 IS NULL OR document.card_type = ?2)
           AND (?3 IS NULL OR document.payment_system = ?3)
           AND (?4 IS NULL OR document.currency = ?4)
         ORDER BY bank.name COLLATE NOCASE, document.payment_system,
                  document.card_type, document.id",
    )?;
    let mut documents = statement
        .query_map(
            params![
                bank_id,
                card_type.map(PaymentCardType::code),
                payment_system.map(PaymentSystem::code),
                currency.map(Currency::code)
            ],
            |row| {
                let payment_system_text = row.get::<_, String>(3)?;
                let payment_system = payment_system_text.parse().map_err(|error| {
                    rusqlite::Error::FromSqlConversionFailure(3, Type::Text, Box::new(error))
                })?;
                let card_type_text = row.get::<_, String>(4)?;
                let card_type = card_type_text.parse().map_err(|error| {
                    rusqlite::Error::FromSqlConversionFailure(4, Type::Text, Box::new(error))
                })?;
                let due_date = row
                    .get::<_, Option<String>>(6)?
                    .map(|value| {
                        NaiveDate::parse_from_str(&value, "%Y-%m-%d").map_err(|error| {
                            rusqlite::Error::FromSqlConversionFailure(
                                6,
                                Type::Text,
                                Box::new(error),
                            )
                        })
                    })
                    .transpose()?;

                Ok(PaymentDocument {
                    id: row.get(0)?,
                    name: row.get(12)?,
                    bank_id: row.get(1)?,
                    bank_name: row.get(2)?,
                    payment_system,
                    card_type,
                    amount: parse_decimal_text(row.get(5)?, 5)?,
                    currency: row
                        .get::<_, Option<String>>(11)?
                        .map(|value| {
                            value.parse().map_err(|error| {
                                rusqlite::Error::FromSqlConversionFailure(
                                    11,
                                    Type::Text,
                                    Box::new(error),
                                )
                            })
                        })
                        .transpose()?,
                    due_date,
                    grace_period_days: row.get(7)?,
                    next_payment_amount: row
                        .get::<_, Option<String>>(8)?
                        .map(|value| parse_decimal_text(value, 8))
                        .transpose()?,
                    affects_deposit_rate: row.get(9)?,
                    min_monthly_spend: row
                        .get::<_, Option<String>>(10)?
                        .map(|value| parse_decimal_text(value, 10))
                        .transpose()?,
                    linked_savings: Vec::new(),
                })
            },
        )?
        .collect::<Result<Vec<_>, _>>()?;

    let document_indexes: HashMap<_, _> = documents
        .iter()
        .enumerate()
        .map(|(index, document)| (document.id, index))
        .collect();
    let mut statement = connection.prepare(
        "SELECT link.document_id, savings.id, savings.title, savings.is_active
         FROM document_rate_links AS link
         JOIN savings ON savings.id = link.savings_id
         ORDER BY savings.title COLLATE NOCASE, savings.id",
    )?;
    let linked_savings = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                LinkedSavingsAccount {
                    id: row.get(1)?,
                    title: row.get(2)?,
                    is_active: row.get(3)?,
                },
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    for (document_id, savings) in linked_savings {
        if let Some(index) = document_indexes.get(&document_id) {
            documents[*index].linked_savings.push(savings);
        }
    }
    Ok(documents)
}

/// Atomically saves a payment document and replaces its linked savings accounts.
pub fn save_payment_document(
    connection: &Connection,
    id: Option<i64>,
    details: &PaymentDocumentDetails,
) -> Result<i64, DbError> {
    save_payment_document_impl(connection, id, details, None)
}

/// Saves an edited card only if its balance still matches the opened form.
pub fn save_payment_document_if_balance_unchanged(
    connection: &Connection,
    id: i64,
    details: &PaymentDocumentDetails,
    expected: Decimal,
) -> Result<i64, DbError> {
    save_payment_document_impl(connection, Some(id), details, Some(expected))
}

fn save_payment_document_impl(
    connection: &Connection,
    id: Option<i64>,
    details: &PaymentDocumentDetails,
    expected: Option<Decimal>,
) -> Result<i64, DbError> {
    details.validate()?;
    let bank_exists = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM banks WHERE id = ?1)",
        [details.bank_id],
        |row| row.get::<_, bool>(0),
    )?;
    if !bank_exists {
        return Err(DbError::PaymentDocumentBankUnavailable);
    }

    let transaction =
        rusqlite::Transaction::new_unchecked(connection, TransactionBehavior::Immediate)?;
    if let (Some(id), Some(expected)) = (id, expected) {
        let current: String = transaction.query_row(
            "SELECT amount FROM payment_documents WHERE id=?1",
            [id],
            |row| row.get(0),
        )?;
        if parse_decimal_text(current, 0)? != expected {
            return Err(DbError::ConcurrentBalanceModification);
        }
    }
    if let Some(id) = id {
        let incompatible = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM incomes WHERE payment_document_id = ?1 AND (?2 <> 'debit' OR currency IS NOT ?3))",
            params![id, details.card_type.code(), details.currency.map(Currency::code)],
            |row| row.get::<_, bool>(0),
        )?;
        if incompatible {
            return Err(DbError::IncomeCardInUse);
        }
        let applied_expenses = transaction.query_row(
            "SELECT EXISTS(
                SELECT 1 FROM expenses
                WHERE payment_document_id = ?1
                  AND payment_document_balance_applied = 1
            )",
            [id],
            |row| row.get::<_, bool>(0),
        )?;
        if applied_expenses && details.card_type == PaymentCardType::Credit {
            return Err(DbError::AppliedExpenseCardType);
        }
        let incompatible_expenses = transaction.query_row(
            "SELECT EXISTS(
                SELECT 1 FROM expenses
                WHERE payment_document_id = ?1
                  AND (
                      currency IS NOT ?2
                      OR (affects_deposit_rate = 1 AND ?3 = 0)
                  )
            )",
            params![
                id,
                details.currency.map(Currency::code),
                details.affects_deposit_rate
            ],
            |row| row.get::<_, bool>(0),
        )?;
        if incompatible_expenses {
            return Err(DbError::ExpenseCardInUse);
        }
    }
    for savings_id in &details.savings_ids {
        let savings_bank_id = transaction
            .query_row(
                "SELECT bank_id FROM savings WHERE id = ?1",
                [savings_id],
                |row| row.get::<_, i64>(0),
            )
            .optional()?
            .ok_or(DbError::PaymentDocumentSavingsUnavailable)?;
        if savings_bank_id != details.bank_id {
            return Err(DbError::PaymentDocumentSavingsBankMismatch);
        }
    }

    let amount = canonical_amount(details.amount);
    let name = details.name.as_deref().map(str::trim);
    let due_date = details
        .due_date
        .map(|date| date.format("%Y-%m-%d").to_string());
    let next_payment_amount = details.next_payment_amount.map(canonical_amount);
    let min_monthly_spend = details.min_monthly_spend.map(canonical_amount);
    let document_id = if let Some(id) = id {
        transaction.execute(
            "DELETE FROM document_rate_links WHERE document_id = ?1",
            [id],
        )?;
        let changed = transaction.execute(
            "UPDATE payment_documents
             SET bank_id = ?1, payment_system = ?2, card_type = ?3, amount = ?4,
                 due_date = ?5, grace_period_days = ?6, next_payment_amount = ?7,
                 affects_deposit_rate = ?8,
                 min_monthly_spend = ?9, currency = ?10, name = ?11
             WHERE id = ?12",
            params![
                details.bank_id,
                details.payment_system.code(),
                details.card_type.code(),
                amount,
                due_date,
                details.grace_period_days,
                next_payment_amount,
                details.affects_deposit_rate,
                min_monthly_spend,
                details.currency.map(Currency::code),
                name,
                id
            ],
        )?;
        if changed == 0 {
            return Err(rusqlite::Error::QueryReturnedNoRows.into());
        }
        id
    } else {
        transaction.execute(
            "INSERT INTO payment_documents (
                bank_id, payment_system, card_type, amount, due_date,
                grace_period_days, next_payment_amount, affects_deposit_rate,
                min_monthly_spend, currency, name
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                details.bank_id,
                details.payment_system.code(),
                details.card_type.code(),
                amount,
                due_date,
                details.grace_period_days,
                next_payment_amount,
                details.affects_deposit_rate,
                min_monthly_spend,
                details.currency.map(Currency::code),
                name
            ],
        )?;
        transaction.last_insert_rowid()
    };

    for savings_id in &details.savings_ids {
        transaction.execute(
            "INSERT INTO document_rate_links (document_id, savings_id) VALUES (?1, ?2)",
            params![document_id, savings_id],
        )?;
    }
    transaction.commit()?;
    Ok(document_id)
}

/// Deletes a payment document and only its associated rate links.
pub fn delete_payment_document(connection: &Connection, id: i64) -> Result<(), DbError> {
    if connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM incomes WHERE payment_document_id = ?1)",
        [id],
        |row| row.get::<_, bool>(0),
    )? {
        return Err(DbError::IncomeCardInUse);
    }
    if connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM expenses WHERE payment_document_id = ?1)",
        [id],
        |row| row.get::<_, bool>(0),
    )? {
        return Err(DbError::ExpenseCardInUse);
    }
    let deleted = connection.execute("DELETE FROM payment_documents WHERE id = ?1", [id])?;
    if deleted == 0 {
        return Err(rusqlite::Error::QueryReturnedNoRows.into());
    }
    Ok(())
}

fn parse_decimal_text(value: String, column: usize) -> Result<Decimal, rusqlite::Error> {
    Decimal::from_str(&value).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(column, Type::Text, Box::new(error))
    })
}

/// Lists categories in display order, optionally including inactive entries.
pub fn list_categories(
    connection: &Connection,
    kind: TransactionKind,
    include_inactive: bool,
) -> Result<Vec<Category>, DbError> {
    let table = category_table(kind);
    let regular_column = match kind {
        TransactionKind::Expense => "is_regular",
        TransactionKind::Income => "0 AS is_regular",
    };
    let mut statement = connection.prepare(&format!(
        "SELECT id, name, parent_id, is_active, {regular_column} FROM {table}
         WHERE (?1 = 1 OR is_active = 1) ORDER BY name COLLATE NOCASE, id"
    ))?;
    let rows = statement.query_map([include_inactive], |row| {
        Ok(Category {
            id: row.get(0)?,
            name: row.get(1)?,
            parent_id: row.get(2)?,
            is_active: row.get(3)?,
            is_regular: match kind {
                TransactionKind::Expense => Some(row.get::<_, bool>(4)?),
                TransactionKind::Income => None,
            },
        })
    })?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// Creates or updates a category after checking its parent and hierarchy.
/// `is_regular` is `None` for income categories (the column does not exist);
/// expense categories store `false` when it is omitted.
pub fn save_category(
    connection: &Connection,
    kind: TransactionKind,
    id: Option<i64>,
    name: &str,
    parent_id: Option<i64>,
    is_active: bool,
    is_regular: Option<bool>,
) -> Result<i64, DbError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(DbError::EmptyName);
    }
    if kind == TransactionKind::Income && is_regular.is_some() {
        return Err(DbError::InvalidCategoryRegularFlag);
    }
    let is_regular = is_regular.unwrap_or(false);
    let table = category_table(kind);
    let existing_parent_id = if let Some(id) = id {
        connection
            .query_row(
                &format!("SELECT parent_id FROM {table} WHERE id = ?1"),
                [id],
                |row| row.get::<_, Option<i64>>(0),
            )
            .optional()?
            .ok_or(rusqlite::Error::QueryReturnedNoRows)?
    } else {
        None
    };
    if let Some(parent_id) = parent_id {
        let parent_active = connection
            .query_row(
                &format!("SELECT is_active FROM {table} WHERE id = ?1"),
                [parent_id],
                |row| row.get::<_, bool>(0),
            )
            .optional()?
            .unwrap_or(false);
        if (!parent_active && existing_parent_id != Some(parent_id)) || id == Some(parent_id) {
            return Err(DbError::CategoryUnavailable);
        }
        if let Some(id) = id {
            let creates_cycle = connection.query_row(
                &format!(
                    "WITH RECURSIVE descendants(id) AS (
                        SELECT id FROM {table} WHERE parent_id = ?1
                        UNION ALL
                        SELECT child.id FROM {table} child
                        JOIN descendants parent ON child.parent_id = parent.id
                    ) SELECT EXISTS(SELECT 1 FROM descendants WHERE id = ?2)"
                ),
                params![id, parent_id],
                |row| row.get::<_, bool>(0),
            )?;
            if creates_cycle {
                return Err(DbError::CategoryCycle);
            }
        }
    }

    if let Some(id) = id {
        let changed = if kind == TransactionKind::Expense {
            connection.execute(
                &format!(
                    "UPDATE {table} SET name = ?1, parent_id = ?2, is_active = ?3, is_regular = ?4
                     WHERE id = ?5"
                ),
                params![name, parent_id, is_active, is_regular, id],
            )?
        } else {
            connection.execute(
                &format!(
                    "UPDATE {table} SET name = ?1, parent_id = ?2, is_active = ?3 WHERE id = ?4"
                ),
                params![name, parent_id, is_active, id],
            )?
        };
        if changed == 0 {
            return Err(rusqlite::Error::QueryReturnedNoRows.into());
        }
        Ok(id)
    } else if kind == TransactionKind::Expense {
        connection.execute(
            &format!(
                "INSERT INTO {table} (name, parent_id, is_active, is_regular)
                 VALUES (?1, ?2, ?3, ?4)"
            ),
            params![name, parent_id, is_active, is_regular],
        )?;
        Ok(connection.last_insert_rowid())
    } else {
        connection.execute(
            &format!("INSERT INTO {table} (name, parent_id, is_active) VALUES (?1, ?2, ?3)"),
            params![name, parent_id, is_active],
        )?;
        Ok(connection.last_insert_rowid())
    }
}

/// Deletes a category only when it has no child categories or transactions.
pub fn delete_category(
    connection: &Connection,
    kind: TransactionKind,
    id: i64,
) -> Result<(), DbError> {
    let (transactions, table) = transaction_tables(kind);
    let children = connection.query_row(
        &format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE parent_id = ?1)"),
        [id],
        |row| row.get::<_, bool>(0),
    )?;
    let used = connection.query_row(
        &format!("SELECT EXISTS(SELECT 1 FROM {transactions} WHERE category_id = ?1)"),
        [id],
        |row| row.get::<_, bool>(0),
    )?;
    if children || used {
        return Err(DbError::EntityInUse);
    }
    let deleted = match connection.execute(&format!("DELETE FROM {table} WHERE id = ?1"), [id]) {
        Ok(deleted) => deleted,
        Err(rusqlite::Error::SqliteFailure(error, _))
            if error.code == rusqlite::ErrorCode::ConstraintViolation =>
        {
            return Err(DbError::EntityInUse);
        }
        Err(error) => return Err(error.into()),
    };
    if deleted == 0 {
        return Err(rusqlite::Error::QueryReturnedNoRows.into());
    }
    Ok(())
}

/// Lists all banks alphabetically.
pub fn list_banks(connection: &Connection) -> Result<Vec<Bank>, DbError> {
    let mut statement = connection
        .prepare("SELECT id, name, comment FROM banks ORDER BY name COLLATE NOCASE, id")?;
    let rows = statement.query_map([], |row| {
        Ok(Bank {
            id: row.get(0)?,
            name: row.get(1)?,
            comment: row.get(2)?,
        })
    })?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// Creates or updates a bank.
pub fn save_bank(
    connection: &Connection,
    id: Option<i64>,
    name: &str,
    comment: &str,
) -> Result<i64, DbError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(DbError::EmptyName);
    }
    if let Some(id) = id {
        let changed = connection.execute(
            "UPDATE banks SET name = ?1, comment = ?2 WHERE id = ?3",
            params![name, comment, id],
        )?;
        if changed == 0 {
            return Err(rusqlite::Error::QueryReturnedNoRows.into());
        }
        Ok(id)
    } else {
        connection.execute(
            "INSERT INTO banks (name, comment) VALUES (?1, ?2)",
            params![name, comment],
        )?;
        Ok(connection.last_insert_rowid())
    }
}

/// Deletes a bank. Foreign-key restrictions protect banks used by later modules.
pub fn delete_bank(connection: &Connection, id: i64) -> Result<(), DbError> {
    let deleted = match connection.execute("DELETE FROM banks WHERE id = ?1", [id]) {
        Ok(deleted) => deleted,
        Err(rusqlite::Error::SqliteFailure(error, _))
            if error.code == rusqlite::ErrorCode::ConstraintViolation =>
        {
            return Err(DbError::EntityInUse);
        }
        Err(error) => return Err(error.into()),
    };
    if deleted == 0 {
        return Err(rusqlite::Error::QueryReturnedNoRows.into());
    }
    Ok(())
}

/// Lists expense places alphabetically.
pub fn list_expense_places(connection: &Connection) -> Result<Vec<ExpensePlace>, DbError> {
    let mut statement = connection
        .prepare("SELECT id, name, comment FROM expense_places ORDER BY name COLLATE NOCASE, id")?;
    let rows = statement.query_map([], |row| {
        Ok(ExpensePlace {
            id: row.get(0)?,
            name: row.get(1)?,
            comment: row.get(2)?,
        })
    })?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// Creates or updates an expense place without altering its comment text.
pub fn save_expense_place(
    connection: &Connection,
    id: Option<i64>,
    name: &str,
    comment: Option<&str>,
) -> Result<i64, DbError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(DbError::EmptyName);
    }
    if let Some(id) = id {
        let changed = connection.execute(
            "UPDATE expense_places SET name = ?1, comment = ?2 WHERE id = ?3",
            params![name, comment, id],
        )?;
        if changed == 0 {
            return Err(rusqlite::Error::QueryReturnedNoRows.into());
        }
        Ok(id)
    } else {
        connection.execute(
            "INSERT INTO expense_places (name, comment) VALUES (?1, ?2)",
            params![name, comment],
        )?;
        Ok(connection.last_insert_rowid())
    }
}

/// Deletes an expense place only when no expense refers to it.
pub fn delete_expense_place(connection: &Connection, id: i64) -> Result<(), DbError> {
    let deleted = match connection.execute("DELETE FROM expense_places WHERE id = ?1", [id]) {
        Ok(deleted) => deleted,
        Err(rusqlite::Error::SqliteFailure(error, _))
            if error.code == rusqlite::ErrorCode::ConstraintViolation =>
        {
            return Err(DbError::EntityInUse);
        }
        Err(error) => return Err(error.into()),
    };
    if deleted == 0 {
        return Err(rusqlite::Error::QueryReturnedNoRows.into());
    }
    Ok(())
}

/// Lists prices matching the optional inclusive date, currency, place, and search filters.
/// Search is case-insensitive and matches the price name or the expense-place name.
pub fn list_prices(
    connection: &Connection,
    filter: finance_core::PriceFilter,
) -> Result<Vec<finance_core::PriceRecord>, DbError> {
    filter.validate()?;
    let mut statement = connection.prepare(
        "SELECT p.id, p.name, p.date, p.amount, p.currency, p.expense_place_id, ep.name
         FROM prices AS p
         JOIN expense_places AS ep ON ep.id = p.expense_place_id
         WHERE (?1 IS NULL OR p.currency = ?1)
           AND (?2 IS NULL OR p.expense_place_id = ?2)
           AND (?3 IS NULL OR p.date >= ?3)
           AND (?4 IS NULL OR p.date <= ?4)",
    )?;
    let rows = statement.query_map(
        params![
            filter.currency.map(Currency::code),
            filter.expense_place_id,
            filter
                .date_from
                .map(|date| date.format("%Y-%m-%d").to_string()),
            filter
                .date_to
                .map(|date| date.format("%Y-%m-%d").to_string()),
        ],
        |row| {
            let date_text = row.get::<_, String>(2)?;
            let date = NaiveDate::parse_from_str(&date_text, "%Y-%m-%d").map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(2, Type::Text, Box::new(error))
            })?;
            let currency_text = row.get::<_, String>(4)?;
            let currency = Currency::from_str(&currency_text).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(4, Type::Text, Box::new(error))
            })?;
            Ok(finance_core::PriceRecord {
                id: row.get(0)?,
                name: row.get(1)?,
                date,
                amount: parse_decimal_text(row.get(3)?, 3)?,
                currency,
                expense_place_id: row.get(5)?,
                expense_place_name: row.get(6)?,
            })
        },
    )?;
    let rows = rows.collect::<Result<Vec<_>, _>>().map_err(DbError::from)?;
    let search = filter.search.trim().to_lowercase();
    if search.is_empty() {
        Ok(rows)
    } else {
        Ok(rows
            .into_iter()
            .filter(|price| {
                price.name.to_lowercase().contains(&search)
                    || price.expense_place_name.to_lowercase().contains(&search)
            })
            .collect())
    }
}

/// Returns unique non-empty price names, ordered for suggestion lists.
pub fn list_price_names(connection: &Connection) -> Result<Vec<String>, DbError> {
    let mut statement = connection.prepare(
        "SELECT DISTINCT name FROM prices WHERE trim(name) <> '' ORDER BY name COLLATE NOCASE",
    )?;
    let names = statement
        .query_map([], |row| row.get(0))?
        .collect::<Result<Vec<String>, _>>()?;
    Ok(names)
}

/// Creates or updates a positive, exact-decimal price.
pub fn save_price(
    connection: &Connection,
    id: Option<i64>,
    name: &str,
    date: NaiveDate,
    amount: Decimal,
    currency: Currency,
    expense_place_id: i64,
) -> Result<i64, DbError> {
    finance_core::validate_price(name, amount)?;
    let name = name.trim();
    let amount = canonical_amount(amount);
    if let Some(id) = id {
        let changed = connection.execute(
            "UPDATE prices SET name = ?1, date = ?2, amount = ?3, currency = ?4,
                               expense_place_id = ?5 WHERE id = ?6",
            params![
                name,
                date.format("%Y-%m-%d").to_string(),
                amount,
                currency.code(),
                expense_place_id,
                id
            ],
        );
        match changed {
            Ok(0) => return Err(rusqlite::Error::QueryReturnedNoRows.into()),
            Ok(_) => return Ok(id),
            Err(rusqlite::Error::SqliteFailure(error, _))
                if error.code == rusqlite::ErrorCode::ConstraintViolation =>
            {
                return Err(DbError::PriceExpensePlaceUnavailable);
            }
            Err(error) => return Err(error.into()),
        }
    }
    match connection.execute(
        "INSERT INTO prices (name, date, amount, currency, expense_place_id)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            name,
            date.format("%Y-%m-%d").to_string(),
            amount,
            currency.code(),
            expense_place_id
        ],
    ) {
        Ok(_) => Ok(connection.last_insert_rowid()),
        Err(rusqlite::Error::SqliteFailure(error, _))
            if error.code == rusqlite::ErrorCode::ConstraintViolation =>
        {
            Err(DbError::PriceExpensePlaceUnavailable)
        }
        Err(error) => Err(error.into()),
    }
}

/// Deletes a price by identifier.
pub fn delete_price(connection: &Connection, id: i64) -> Result<(), DbError> {
    let deleted = connection.execute("DELETE FROM prices WHERE id = ?1", [id])?;
    if deleted == 0 {
        return Err(rusqlite::Error::QueryReturnedNoRows.into());
    }
    Ok(())
}

fn category_table(kind: TransactionKind) -> &'static str {
    match kind {
        TransactionKind::Income => "income_categories",
        TransactionKind::Expense => "expense_categories",
    }
}

fn insert_category_seed(
    connection: &Connection,
    kind: TransactionKind,
    categories: &[CategorySeed],
    parent_id: Option<i64>,
) -> Result<(), rusqlite::Error> {
    let table = category_table(kind);
    for category in categories {
        connection.execute(
            &format!("INSERT INTO {table} (name, parent_id, is_active) VALUES (?1, ?2, 1)"),
            params![category.name, parent_id],
        )?;
        let category_id = connection.last_insert_rowid();
        insert_category_seed(connection, kind, category.children, Some(category_id))?;
    }
    Ok(())
}

fn insert_default_categories(connection: &Connection) -> Result<(), rusqlite::Error> {
    insert_category_seed(
        connection,
        TransactionKind::Income,
        INCOME_CATEGORY_SEED,
        None,
    )?;
    insert_category_seed(
        connection,
        TransactionKind::Expense,
        EXPENSE_CATEGORY_SEED,
        None,
    )
}

fn transaction_tables(kind: TransactionKind) -> (&'static str, &'static str) {
    match kind {
        TransactionKind::Income => ("incomes", "income_categories"),
        TransactionKind::Expense => ("expenses", "expense_categories"),
    }
}

fn create_migration_history(connection: &Connection) -> Result<(), rusqlite::Error> {
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version INTEGER PRIMARY KEY NOT NULL,
            applied_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        );",
    )
}

fn apply_migrations(connection: &mut Connection, database_path: &Path) -> Result<(), DbError> {
    let current_version = detect_migration_version(connection)?;
    let latest_version = MIGRATIONS.last().map_or(0, |migration| migration.version);

    if current_version == Some(latest_version) {
        return Ok(());
    }

    let initial_data_version = database_data_version(connection)?;
    if current_version.is_some() {
        backup_before_migration(connection, database_path, latest_version)?;
    }

    let rebuilds_tables_with_foreign_keys = MIGRATIONS.iter().any(|migration| {
        matches!(migration.version, 8 | 15) && migration.version > current_version.unwrap_or(0)
    });
    if rebuilds_tables_with_foreign_keys {
        connection.execute_batch("PRAGMA foreign_keys = OFF;")?;
    }

    let migration_result = (|| {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if database_data_version(&transaction)? != initial_data_version
            || detect_migration_version(&transaction)? != current_version
        {
            return Err(DbError::ConcurrentDatabaseModification);
        }

        create_migration_history(&transaction)?;
        for migration in MIGRATIONS
            .iter()
            .filter(|migration| migration.version > current_version.unwrap_or(0))
        {
            transaction.execute_batch(migration.sql)?;
            transaction.execute(
                "INSERT INTO schema_migrations (version) VALUES (?1)",
                [migration.version],
            )?;
        }

        if current_version.is_none() {
            insert_default_categories(&transaction)?;
        }

        if rebuilds_tables_with_foreign_keys {
            let foreign_key_violation = transaction
                .query_row(
                    "SELECT \"table\", rowid, parent FROM pragma_foreign_key_check LIMIT 1",
                    [],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, Option<i64>>(1)?,
                            row.get::<_, String>(2)?,
                        ))
                    },
                )
                .optional()?;
            if let Some((table, row_id, parent)) = foreign_key_violation {
                return Err(DbError::ForeignKeyIntegrity(format!(
                    "таблица {table}, строка {row_id:?}, ссылка на {parent}"
                )));
            }
        }

        transaction.commit()?;
        Ok(())
    })();

    if rebuilds_tables_with_foreign_keys {
        connection.execute_batch("PRAGMA foreign_keys = ON;")?;
    }
    migration_result
}

fn detect_migration_version(connection: &Connection) -> Result<Option<i64>, DbError> {
    let history_exists = connection.query_row(
        "SELECT EXISTS (
            SELECT 1 FROM sqlite_master
            WHERE type = 'table' AND name = 'schema_migrations'
        )",
        [],
        |row| row.get::<_, bool>(0),
    )?;

    if !history_exists {
        return if has_user_schema_objects(connection)? {
            Err(DbError::UnrecognizedSchema)
        } else {
            Ok(None)
        };
    }

    let mut statement =
        connection.prepare("SELECT version FROM schema_migrations ORDER BY version")?;
    let versions = statement
        .query_map([], |row| row.get::<_, i64>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    if versions.is_empty() {
        return if has_user_schema_objects(connection)? {
            Err(DbError::UnrecognizedSchema)
        } else {
            Ok(None)
        };
    }

    let supported_version = MIGRATIONS.last().map_or(0, |migration| migration.version);
    let found_version = *versions.last().ok_or(DbError::InvalidMigrationHistory)?;
    if found_version > supported_version {
        return Err(DbError::UnsupportedSchemaVersion {
            found: found_version,
            supported: supported_version,
        });
    }

    if versions
        .iter()
        .enumerate()
        .any(|(index, version)| *version != index as i64 + 1)
    {
        return Err(DbError::InvalidMigrationHistory);
    }

    Ok(Some(found_version))
}

fn has_user_schema_objects(connection: &Connection) -> Result<bool, rusqlite::Error> {
    connection.query_row(
        "SELECT EXISTS (
            SELECT 1 FROM sqlite_master
            WHERE name NOT LIKE 'sqlite_%' AND name <> 'schema_migrations'
        )",
        [],
        |row| row.get(0),
    )
}

fn database_data_version(connection: &Connection) -> Result<i64, rusqlite::Error> {
    connection.query_row("PRAGMA data_version", [], |row| row.get(0))
}

fn backup_before_migration(
    connection: &Connection,
    database_path: &Path,
    target_version: i64,
) -> Result<(), DbError> {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(std::io::Error::other)?
        .as_nanos();
    let stem = database_path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("database");
    let backup_path = database_path.with_file_name(format!(
        "{stem}.before-migration-v{target_version}-{timestamp}.db"
    ));
    connection.execute("VACUUM INTO ?1", [backup_path.to_string_lossy().as_ref()])?;
    Ok(())
}

const TRANSFER_SELECT: &str = "SELECT t.id, t.operation_date, t.operation_type,
        t.source_kind, t.source_payment_document_id, t.source_savings_id,
        t.destination_kind, t.destination_payment_document_id, t.destination_savings_id,
        t.amount, t.currency, t.comment
 FROM transfers AS t";

fn parse_transfer_row(row: &rusqlite::Row<'_>) -> Result<TransferRecord, rusqlite::Error> {
    let date_text: String = row.get(1)?;
    let operation_date = NaiveDate::parse_from_str(&date_text, "%Y-%m-%d").map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(1, Type::Text, Box::new(error))
    })?;
    let operation_type_text: String = row.get(2)?;
    let operation_type = operation_type_text
        .parse::<TransferOperationType>()
        .map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(2, Type::Text, Box::new(error))
        })?;
    let source_kind: String = row.get(3)?;
    let source_card: Option<i64> = row.get(4)?;
    let source_savings: Option<i64> = row.get(5)?;
    let source = TransferEndpoint::from_code(&source_kind, source_card, source_savings).map_err(
        |error| rusqlite::Error::FromSqlConversionFailure(3, Type::Text, Box::new(error)),
    )?;
    let destination_kind: String = row.get(6)?;
    let destination_card: Option<i64> = row.get(7)?;
    let destination_savings: Option<i64> = row.get(8)?;
    let destination =
        TransferEndpoint::from_code(&destination_kind, destination_card, destination_savings)
            .map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(6, Type::Text, Box::new(error))
            })?;
    let currency_text: String = row.get(10)?;
    let currency = currency_text.parse::<Currency>().map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(10, Type::Text, Box::new(error))
    })?;
    Ok(TransferRecord {
        id: row.get(0)?,
        operation_date,
        operation_type,
        source,
        destination,
        amount: parse_decimal_text(row.get(9)?, 9)?,
        currency,
        comment: row.get(11)?,
    })
}

fn load_transfer(connection: &Connection, id: i64) -> Result<TransferRecord, DbError> {
    let query = format!("{TRANSFER_SELECT} WHERE t.id = ?1");
    Ok(connection.query_row(&query, [id], parse_transfer_row)?)
}

fn normalized_transfer_comment(comment: Option<&str>) -> Option<String> {
    comment
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn validate_transfer_endpoint(
    connection: &Connection,
    endpoint: &TransferEndpoint,
    currency: Currency,
    require_active_savings: bool,
) -> Result<(), DbError> {
    match endpoint {
        TransferEndpoint::External | TransferEndpoint::Cash => Ok(()),
        TransferEndpoint::Card(id) => {
            let (card_type_text, currency_text): (String, Option<String>) = connection.query_row(
                "SELECT card_type, currency FROM payment_documents WHERE id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            let card_type = card_type_text.parse::<PaymentCardType>()?;
            finance_core::validate_transfer_card_type(card_type)?;
            let account_currency = currency_text
                .as_deref()
                .map(str::parse::<Currency>)
                .transpose()?;
            finance_core::validate_transfer_account_currency(account_currency, currency)?;
            Ok(())
        }
        TransferEndpoint::Savings(id) => {
            let (is_active, currency_text): (bool, Option<String>) = connection.query_row(
                "SELECT is_active, currency FROM savings WHERE id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            if require_active_savings {
                finance_core::validate_transfer_savings_active(is_active)?;
            }
            let account_currency = currency_text
                .as_deref()
                .map(str::parse::<Currency>)
                .transpose()?;
            finance_core::validate_transfer_account_currency(account_currency, currency)?;
            Ok(())
        }
    }
}

fn adjust_savings_balance(connection: &Connection, id: i64, delta: Decimal) -> Result<(), DbError> {
    let text: String =
        connection.query_row("SELECT amount FROM savings WHERE id = ?1", [id], |row| {
            row.get(0)
        })?;
    let balance = parse_decimal_text(text, 0)?;
    let updated = balance
        .checked_add(delta)
        .ok_or(DbError::TransferOverflow)?;
    if updated.checked_sub(delta) != Some(balance) || updated.checked_sub(balance) != Some(delta) {
        return Err(DbError::TransferOverflow);
    }
    if updated <= Decimal::ZERO {
        return Err(DbError::InsufficientFunds);
    }
    connection.execute(
        "UPDATE savings SET amount = ?1 WHERE id = ?2",
        params![canonical_amount(updated), id],
    )?;
    Ok(())
}

fn map_transfer_card_error(error: DbError) -> DbError {
    match error {
        DbError::InsufficientCardBalance => DbError::InsufficientFunds,
        DbError::CardBalanceOverflow => DbError::TransferOverflow,
        other => other,
    }
}

fn apply_transfer_legs(
    connection: &Connection,
    source: TransferEndpoint,
    destination: TransferEndpoint,
    amount: Decimal,
    direction: Decimal,
) -> Result<(), DbError> {
    let credit = amount
        .checked_mul(direction)
        .ok_or(DbError::TransferOverflow)?;
    let debit = Decimal::ZERO
        .checked_sub(credit)
        .ok_or(DbError::TransferOverflow)?;
    match source {
        TransferEndpoint::Card(id) => {
            adjust_card_balance(connection, id, debit).map_err(map_transfer_card_error)?;
        }
        TransferEndpoint::Savings(id) => adjust_savings_balance(connection, id, debit)?,
        TransferEndpoint::External | TransferEndpoint::Cash => {}
    }
    match destination {
        TransferEndpoint::Card(id) => {
            adjust_card_balance(connection, id, credit).map_err(map_transfer_card_error)?;
        }
        TransferEndpoint::Savings(id) => adjust_savings_balance(connection, id, credit)?,
        TransferEndpoint::External | TransferEndpoint::Cash => {}
    }
    Ok(())
}

/// Atomic transfer save with exact balance changes on both participating accounts.
pub fn save_transfer(
    connection: &Connection,
    id: Option<i64>,
    transfer: &TransferDetails,
) -> Result<i64, DbError> {
    let transaction =
        rusqlite::Transaction::new_unchecked(connection, TransactionBehavior::Immediate)?;
    let saved_id = save_transfer_in_transaction(&transaction, id, transfer)?;
    transaction.commit()?;
    Ok(saved_id)
}

fn save_transfer_in_transaction(
    connection: &Connection,
    id: Option<i64>,
    transfer: &TransferDetails,
) -> Result<i64, DbError> {
    transfer.validate()?;
    validate_transfer_endpoint(connection, &transfer.source, transfer.currency, true)?;
    validate_transfer_endpoint(connection, &transfer.destination, transfer.currency, true)?;

    let saved_id = if let Some(id) = id {
        let previous = load_transfer(connection, id)?;
        apply_transfer_legs(
            connection,
            previous.source,
            previous.destination,
            previous.amount,
            Decimal::NEGATIVE_ONE,
        )?;
        let changed = connection.execute(
            "UPDATE transfers
             SET operation_date = ?1, operation_type = ?2, source_kind = ?3,
                 source_payment_document_id = ?4, source_savings_id = ?5,
                 destination_kind = ?6, destination_payment_document_id = ?7,
                 destination_savings_id = ?8, amount = ?9, currency = ?10, comment = ?11
             WHERE id = ?12",
            params![
                transfer.operation_date.format("%Y-%m-%d").to_string(),
                transfer.operation_type.code(),
                transfer.source.kind_code(),
                transfer.source.payment_document_id(),
                transfer.source.savings_id(),
                transfer.destination.kind_code(),
                transfer.destination.payment_document_id(),
                transfer.destination.savings_id(),
                canonical_amount(transfer.amount),
                transfer.currency.code(),
                normalized_transfer_comment(transfer.comment.as_deref()),
                id,
            ],
        )?;
        if changed == 0 {
            return Err(rusqlite::Error::QueryReturnedNoRows.into());
        }
        id
    } else {
        connection.execute(
            "INSERT INTO transfers (
                 operation_date, operation_type, source_kind, source_payment_document_id,
                 source_savings_id, destination_kind, destination_payment_document_id,
                 destination_savings_id, amount, currency, comment, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                transfer.operation_date.format("%Y-%m-%d").to_string(),
                transfer.operation_type.code(),
                transfer.source.kind_code(),
                transfer.source.payment_document_id(),
                transfer.source.savings_id(),
                transfer.destination.kind_code(),
                transfer.destination.payment_document_id(),
                transfer.destination.savings_id(),
                canonical_amount(transfer.amount),
                transfer.currency.code(),
                normalized_transfer_comment(transfer.comment.as_deref()),
                Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string(),
            ],
        )?;
        connection.last_insert_rowid()
    };

    apply_transfer_legs(
        connection,
        transfer.source,
        transfer.destination,
        transfer.amount,
        Decimal::ONE,
    )?;
    Ok(saved_id)
}

/// Deletes a transfer and reverses both balance legs atomically.
pub fn delete_transfer(connection: &Connection, id: i64) -> Result<(), DbError> {
    let transaction =
        rusqlite::Transaction::new_unchecked(connection, TransactionBehavior::Immediate)?;
    let record = load_transfer(&transaction, id)?;
    apply_transfer_legs(
        &transaction,
        record.source,
        record.destination,
        record.amount,
        Decimal::NEGATIVE_ONE,
    )?;
    let deleted = transaction.execute("DELETE FROM transfers WHERE id = ?1", [id])?;
    if deleted == 0 {
        return Err(rusqlite::Error::QueryReturnedNoRows.into());
    }
    transaction.commit()?;
    Ok(())
}

/// Lists transfers; date boundaries are inclusive. All filters are combined with AND.
#[allow(clippy::too_many_arguments)]
pub fn list_transfers_filtered(
    connection: &Connection,
    date_from: Option<NaiveDate>,
    date_to: Option<NaiveDate>,
    operation_type: Option<TransferOperationType>,
    source: Option<TransferEndpoint>,
    destination: Option<TransferEndpoint>,
    currency: Option<Currency>,
    search: &str,
) -> Result<Vec<TransferRecord>, DbError> {
    let query = format!(
        "{TRANSFER_SELECT}
         LEFT JOIN payment_documents AS source_card
            ON source_card.id = t.source_payment_document_id
         LEFT JOIN savings AS source_savings
            ON source_savings.id = t.source_savings_id
         LEFT JOIN payment_documents AS destination_card
            ON destination_card.id = t.destination_payment_document_id
         LEFT JOIN savings AS destination_savings
            ON destination_savings.id = t.destination_savings_id
         WHERE (?1 IS NULL OR date(t.operation_date) >= date(?1))
           AND (?2 IS NULL OR date(t.operation_date) <= date(?2))
           AND (?3 IS NULL OR t.operation_type = ?3)
           AND (?4 IS NULL OR t.source_kind = ?4)
           AND (?5 IS NULL OR t.source_payment_document_id = ?5)
           AND (?6 IS NULL OR t.source_savings_id = ?6)
           AND (?7 IS NULL OR t.destination_kind = ?7)
           AND (?8 IS NULL OR t.destination_payment_document_id = ?8)
           AND (?9 IS NULL OR t.destination_savings_id = ?9)
           AND (?10 IS NULL OR t.currency = ?10)
           AND (
               ?11 IS NULL
               OR instr(coalesce(t.comment, '') || ' ' || coalesce(source_card.name, '')
                        || ' ' || coalesce(source_savings.title, '') || ' '
                        || coalesce(destination_card.name, '') || ' '
                        || coalesce(destination_savings.title, ''), ?11) > 0
               OR instr(coalesce(t.comment, '') || ' ' || coalesce(source_card.name, '')
                        || ' ' || coalesce(source_savings.title, '') || ' '
                        || coalesce(destination_card.name, '') || ' '
                        || coalesce(destination_savings.title, ''), ?12) > 0
               OR instr(coalesce(t.comment, '') || ' ' || coalesce(source_card.name, '')
                        || ' ' || coalesce(source_savings.title, '') || ' '
                        || coalesce(destination_card.name, '') || ' '
                        || coalesce(destination_savings.title, ''), ?13) > 0
           )
         ORDER BY t.operation_date DESC, t.id DESC"
    );
    let search = search.trim();
    let search_lower = search.to_lowercase();
    let search_upper = search.to_uppercase();
    let mut statement = connection.prepare(&query)?;
    let rows = statement.query_map(
        params![
            date_from.map(|date| date.format("%Y-%m-%d").to_string()),
            date_to.map(|date| date.format("%Y-%m-%d").to_string()),
            operation_type.map(TransferOperationType::code),
            source.map(TransferEndpoint::kind_code),
            source.and_then(TransferEndpoint::payment_document_id),
            source.and_then(TransferEndpoint::savings_id),
            destination.map(TransferEndpoint::kind_code),
            destination.and_then(TransferEndpoint::payment_document_id),
            destination.and_then(TransferEndpoint::savings_id),
            currency.map(Currency::code),
            (!search.is_empty()).then_some(search),
            (!search_lower.is_empty()).then_some(search_lower.as_str()),
            (!search_upper.is_empty()).then_some(search_upper.as_str()),
        ],
        parse_transfer_row,
    )?;
    rows.collect::<Result<Vec<_>, _>>().map_err(DbError::from)
}

/// List all operation templates filtered by kind and search term.
pub fn list_operation_templates(
    connection: &Connection,
    kind: Option<TransactionKind>,
    search: &str,
) -> Result<Vec<OperationTemplate>, DbError> {
    let query = "SELECT id, kind, name, operation_date, amount, currency,
                        income_category_id, expense_category_id, payment_document_id,
                        expense_place_id, affects_deposit_rate, comment
                 FROM operation_templates
                 WHERE (?1 IS NULL OR kind = ?1)
                   AND (
                       ?2 IS NULL
                       OR instr(name, ?2) > 0
                       OR instr(name, ?3) > 0
                       OR instr(name, ?4) > 0
                       OR instr(name_key, ?3) > 0
                   )
                 ORDER BY name COLLATE NOCASE, id";

    let search_trimmed = search.trim();
    let search_lower = search_trimmed.to_lowercase();
    let search_upper = search_trimmed.to_uppercase();

    let mut statement = connection.prepare(query)?;
    let rows = statement.query_map(
        params![
            kind.map(|k| match k {
                TransactionKind::Income => "income",
                TransactionKind::Expense => "expense",
            }),
            (!search_trimmed.is_empty()).then_some(search_trimmed),
            (!search_lower.is_empty()).then_some(search_lower.as_str()),
            (!search_upper.is_empty()).then_some(search_upper.as_str()),
        ],
        parse_template_row,
    )?;
    rows.collect::<Result<Vec<_>, _>>().map_err(DbError::from)
}

fn parse_template_row(row: &rusqlite::Row) -> rusqlite::Result<OperationTemplate> {
    let kind_str: String = row.get(1)?;
    let kind = match kind_str.as_str() {
        "income" => TransactionKind::Income,
        "expense" => TransactionKind::Expense,
        _ => return Err(rusqlite::Error::InvalidQuery),
    };

    let operation_date_str: Option<String> = row.get(3)?;
    let operation_date = operation_date_str
        .as_deref()
        .map(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d"))
        .transpose()
        .map_err(|_| rusqlite::Error::InvalidQuery)?;

    let amount_str: Option<String> = row.get(4)?;
    let amount = amount_str
        .as_deref()
        .map(Decimal::from_str)
        .transpose()
        .map_err(|_| rusqlite::Error::InvalidQuery)?;

    let currency_str: Option<String> = row.get(5)?;
    let currency = currency_str
        .as_deref()
        .map(Currency::from_str)
        .transpose()
        .map_err(|_| rusqlite::Error::InvalidQuery)?;

    let affects_deposit_rate_int: Option<i64> = row.get(10)?;
    let affects_deposit_rate = affects_deposit_rate_int.map(|v| v != 0);

    Ok(OperationTemplate {
        id: row.get(0)?,
        kind,
        name: row.get(2)?,
        operation_date,
        amount,
        currency,
        income_category_id: row.get(6)?,
        expense_category_id: row.get(7)?,
        payment_document_id: row.get(8)?,
        expense_place_id: row.get(9)?,
        affects_deposit_rate,
        comment: row.get(11)?,
    })
}

/// Save or update an operation template. Returns the template ID.
pub fn save_operation_template(
    connection: &Connection,
    id: Option<i64>,
    details: &OperationTemplateDetails,
) -> Result<i64, DbError> {
    details.validate()?;

    let name_key = details.name.trim().to_lowercase();
    let kind_str = match details.kind {
        TransactionKind::Income => "income",
        TransactionKind::Expense => "expense",
    };

    let date_str = details
        .operation_date
        .map(|d| d.format("%Y-%m-%d").to_string());
    let amount_str = details.amount.map(|a| a.to_string());
    let currency_str = details.currency.map(|c| c.code().to_string());
    let comment_str = details
        .comment
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.to_string());

    match id {
        None => {
            connection.execute(
                "INSERT INTO operation_templates (
                    kind, name, name_key, operation_date, amount, currency,
                    income_category_id, expense_category_id, payment_document_id,
                    expense_place_id, affects_deposit_rate, comment
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    kind_str,
                    details.name.trim(),
                    name_key,
                    date_str,
                    amount_str,
                    currency_str,
                    details.income_category_id,
                    details.expense_category_id,
                    details.payment_document_id,
                    details.expense_place_id,
                    details.affects_deposit_rate.map(|b| if b { 1 } else { 0 }),
                    comment_str,
                ],
            )?;
            Ok(connection.last_insert_rowid())
        }
        Some(existing_id) => {
            connection.execute(
                "UPDATE operation_templates SET
                    kind = ?1, name = ?2, name_key = ?3, operation_date = ?4, amount = ?5,
                    currency = ?6, income_category_id = ?7, expense_category_id = ?8,
                    payment_document_id = ?9, expense_place_id = ?10,
                    affects_deposit_rate = ?11, comment = ?12
                WHERE id = ?13",
                params![
                    kind_str,
                    details.name.trim(),
                    name_key,
                    date_str,
                    amount_str,
                    currency_str,
                    details.income_category_id,
                    details.expense_category_id,
                    details.payment_document_id,
                    details.expense_place_id,
                    details.affects_deposit_rate.map(|b| if b { 1 } else { 0 }),
                    comment_str,
                    existing_id,
                ],
            )?;
            Ok(existing_id)
        }
    }
}

/// Delete an operation template by ID.
pub fn delete_operation_template(connection: &Connection, id: i64) -> Result<(), DbError> {
    connection.execute("DELETE FROM operation_templates WHERE id = ?1", params![id])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use chrono::NaiveDate;
    use finance_core::{
        summarize_analysis, AnalysisSlice, AnalysisSliceQuery, Category, Currency,
        CurrencyDefinition, DomainError, ExpensePlace, InterestDestination,
        OperationTemplateDetails, PaymentCardType, PaymentDocumentDetails, PaymentDocumentFilter,
        PaymentSystem, PriceFilter, RegularExpenseFilter, SavingsDetails, SavingsTerm,
        TransactionKind, TransferDetails, TransferEndpoint, TransferOperationType,
    };
    use rusqlite::{params, Connection, OpenFlags};
    use rust_decimal::Decimal;
    use std::collections::{BTreeSet, HashMap};
    use std::str::FromStr;
    use std::time::Instant;

    use super::{
        add_currency, delete_bank, delete_category, delete_currency, delete_expense_place,
        delete_operation_template, delete_payment_document, delete_price, delete_savings,
        delete_transfer, export_database_backup_from_path, get_app_setting,
        has_pending_database_import, initialize, list_categories, list_currencies,
        list_expense_places, list_operation_templates, list_payment_documents,
        list_payment_documents_filtered, list_price_names, list_prices, list_savings,
        list_savings_filtered, list_transaction_amounts, list_transaction_comments,
        list_transactions, list_transactions_filtered, list_transactions_filtered_by_place,
        list_transactions_filtered_by_regular, list_transfers_filtered, load_analysis_slice_report,
        load_analysis_transactions, load_analysis_transactions_by_category,
        load_dated_analysis_transactions_by_category, restore_pending_database_import, save_bank,
        save_category, save_expense_place, save_next_payment, save_operation_template,
        save_payment_document, save_price, save_savings, save_savings_interest_accrual,
        save_transaction, save_transaction_with_card,
        save_transaction_with_card_and_rate_effect_and_place, save_transfer, set_app_setting,
        set_currency_exchange_rate, set_primary_currency, stage_database_import, CategorySeed,
        DbError, NextPaymentExpense, SavingsInterestIncome, SavingsInterestIncomeRecipient,
        EXPENSE_CATEGORY_SEED, INCOME_CATEGORY_SEED, MIGRATIONS,
    };

    fn transfer_fixture() -> (tempfile::TempDir, Connection, i64, i64, i64) {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        let bank_id = save_bank(&connection, None, "Банк переводов", "").unwrap();

        let mut first_card = payment_document_details(bank_id);
        first_card.name = Some("Карта источник".to_owned());
        first_card.amount = Decimal::from_str("1000.5").unwrap();
        first_card.currency = Some(Currency::Rub);
        let first_card_id = save_payment_document(&connection, None, &first_card).unwrap();

        let mut second_card = payment_document_details(bank_id);
        second_card.name = Some("Карта получатель".to_owned());
        second_card.amount = Decimal::from_str("100.25").unwrap();
        second_card.currency = Some(Currency::Rub);
        let second_card_id = save_payment_document(&connection, None, &second_card).unwrap();

        let mut account = savings_details(bank_id);
        account.title = "Накопление для переводов".to_owned();
        account.amount = Decimal::from_str("500.75").unwrap();
        account.currency = Some(Currency::Rub);
        account.term_type = SavingsTerm::Unlimited;
        account.term_end_date = None;
        let savings_id = save_savings(&connection, None, &account).unwrap();

        (
            directory,
            connection,
            first_card_id,
            second_card_id,
            savings_id,
        )
    }

    fn card_balance(connection: &Connection, id: i64) -> String {
        connection
            .query_row(
                "SELECT amount FROM payment_documents WHERE id = ?1",
                [id],
                |row| row.get::<_, String>(0),
            )
            .unwrap()
    }

    fn savings_balance(connection: &Connection, id: i64) -> String {
        connection
            .query_row("SELECT amount FROM savings WHERE id = ?1", [id], |row| {
                row.get::<_, String>(0)
            })
            .unwrap()
    }

    fn transfer_details(
        operation_type: TransferOperationType,
        source: TransferEndpoint,
        destination: TransferEndpoint,
        amount: &str,
    ) -> TransferDetails {
        TransferDetails {
            operation_date: NaiveDate::from_ymd_opt(2026, 11, 21).unwrap(),
            operation_type,
            source,
            destination,
            amount: Decimal::from_str(amount).unwrap(),
            currency: Currency::Rub,
            comment: Some("  перевод  ".to_owned()),
        }
    }

    #[test]
    fn v12_migration_creates_transfer_schema() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        let version: i64 = connection
            .query_row("SELECT max(version) FROM schema_migrations", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(version, MIGRATIONS.last().unwrap().version);
        let triggers: i64 = connection
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type = 'trigger' AND name LIKE 'transfers_%'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(triggers, 8);
    }

    #[test]
    fn transfer_top_up_and_delete_change_only_the_destination_balance() {
        let (_directory, connection, card_id, _, _) = transfer_fixture();
        let details = transfer_details(
            TransferOperationType::TopUp,
            TransferEndpoint::External,
            TransferEndpoint::Card(card_id),
            "12.34567890123456789012",
        );
        let id = save_transfer(&connection, None, &details).unwrap();

        assert_eq!(
            card_balance(&connection, card_id),
            "1012.84567890123456789012"
        );
        let records =
            list_transfers_filtered(&connection, None, None, None, None, None, None, "").unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].comment.as_deref(), Some("перевод"));

        delete_transfer(&connection, id).unwrap();
        assert_eq!(card_balance(&connection, card_id), "1000.5");
        assert!(
            list_transfers_filtered(&connection, None, None, None, None, None, None, "")
                .unwrap()
                .is_empty()
        );
    }

    fn savings_details(bank_id: i64) -> SavingsDetails {
        SavingsDetails {
            bank_id,
            title: "Семейный резерв".to_owned(),
            amount: Decimal::from_str("12345678901234567890.1234").unwrap(),
            currency: None,
            base_rate: Decimal::from_str("5.25").unwrap(),
            rate_after_threshold: Some(Decimal::from_str("7.5").unwrap()),
            threshold_amount: Some(Decimal::from_str("50000.75").unwrap()),
            opened_date: NaiveDate::from_ymd_opt(2024, 11, 5),
            interest_accrual_date: NaiveDate::from_ymd_opt(2024, 12, 5),
            term_type: SavingsTerm::Limited,
            term_end_date: NaiveDate::from_ymd_opt(2027, 11, 18),
            interest_destination: InterestDestination::Reinvest,
            is_active: true,
        }
    }

    fn payment_document_details(bank_id: i64) -> PaymentDocumentDetails {
        PaymentDocumentDetails {
            name: None,
            bank_id,
            payment_system: PaymentSystem::MasterCard,
            card_type: PaymentCardType::Debit,
            amount: Decimal::from_str("12345678901234567890.1234").unwrap(),
            currency: None,
            due_date: None,
            grace_period_days: None,
            next_payment_amount: None,
            affects_deposit_rate: false,
            min_monthly_spend: None,
            savings_ids: Vec::new(),
        }
    }

    fn transaction_filter_fixture(
        kind: TransactionKind,
    ) -> (tempfile::TempDir, Connection, i64, i64, i64) {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        let first_bank_id = save_bank(&connection, None, "Банк первый", "").unwrap();
        let second_bank_id = save_bank(&connection, None, "Банк второй", "").unwrap();
        let category_id =
            save_category(&connection, kind, None, "Категория", None, true, None).unwrap();

        let mut first_card_details = payment_document_details(first_bank_id);
        first_card_details.currency = Some(Currency::Rub);
        let first_card_id = save_payment_document(&connection, None, &first_card_details).unwrap();
        let mut second_card_details = payment_document_details(second_bank_id);
        second_card_details.currency = Some(Currency::Rub);
        let second_card_id =
            save_payment_document(&connection, None, &second_card_details).unwrap();

        for (card_id, comment) in [
            (Some(first_card_id), "Карта первого банка"),
            (Some(second_card_id), "Карта второго банка"),
            (None, "Без карты"),
        ] {
            save_transaction_with_card(
                &connection,
                kind,
                None,
                NaiveDate::from_ymd_opt(2026, 11, 21).unwrap(),
                category_id,
                Decimal::ONE,
                Currency::Rub,
                comment,
                card_id,
            )
            .unwrap();
        }

        (
            directory,
            connection,
            first_bank_id,
            first_card_id,
            second_card_id,
        )
    }

    fn expense_place_fixture() -> (tempfile::TempDir, Connection, i64, i64) {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        let category_id = save_category(
            &connection,
            TransactionKind::Expense,
            None,
            "Покупки",
            None,
            true,
            Some(false),
        )
        .unwrap();
        let place_id = save_expense_place(&connection, None, "Магазин у дома", None).unwrap();
        (directory, connection, category_id, place_id)
    }

    fn next_payment_fixture() -> (tempfile::TempDir, Connection, i64, i64, i64, i64) {
        let (directory, connection, category_id, place_id) = expense_place_fixture();
        let bank_id = save_bank(&connection, None, "Банк платежа", "").unwrap();
        let mut credit = payment_document_details(bank_id);
        credit.card_type = PaymentCardType::Credit;
        credit.amount = Decimal::from(5000);
        credit.currency = Some(Currency::Rub);
        credit.due_date = NaiveDate::from_ymd_opt(2026, 12, 10);
        credit.grace_period_days = Some(30);
        let credit_card_id = save_payment_document(&connection, None, &credit).unwrap();

        let mut debit = payment_document_details(bank_id);
        debit.amount = Decimal::from(2000);
        debit.currency = Some(Currency::Rub);
        let debit_card_id = save_payment_document(&connection, None, &debit).unwrap();

        (
            directory,
            connection,
            credit_card_id,
            debit_card_id,
            category_id,
            place_id,
        )
    }

    fn next_payment_expense(
        date: NaiveDate,
        category_id: i64,
        payment_document_id: Option<i64>,
        expense_place_id: Option<i64>,
    ) -> NextPaymentExpense {
        NextPaymentExpense {
            date,
            category_id,
            amount: Decimal::from_str("250.75").unwrap(),
            currency: Currency::Rub,
            comment: "Погашение кредитной карты".to_owned(),
            payment_document_id,
            expense_place_id,
            affects_deposit_rate: false,
        }
    }

    fn savings_interest_fixture(
        savings_currency: Option<Currency>,
    ) -> (tempfile::TempDir, Connection, i64, i64, i64) {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        let bank_id = save_bank(&connection, None, "Банк начисления", "").unwrap();
        let income_category_id = save_category(
            &connection,
            TransactionKind::Income,
            None,
            "Проценты",
            None,
            true,
            None,
        )
        .unwrap();

        let mut savings = savings_details(bank_id);
        savings.amount = Decimal::from_str("500.75").unwrap();
        savings.currency = savings_currency;
        savings.interest_accrual_date = NaiveDate::from_ymd_opt(2026, 10, 10);
        savings.interest_destination = InterestDestination::Reinvest;
        savings.term_type = SavingsTerm::Unlimited;
        savings.term_end_date = None;
        let savings_id = save_savings(&connection, None, &savings).unwrap();

        let mut debit_card = payment_document_details(bank_id);
        debit_card.name = Some("Дебетовая карта начисления".to_owned());
        debit_card.amount = Decimal::from(1_000);
        debit_card.currency = Some(Currency::Rub);
        let debit_card_id = save_payment_document(&connection, None, &debit_card).unwrap();

        (
            directory,
            connection,
            savings_id,
            income_category_id,
            debit_card_id,
        )
    }

    fn savings_interest_income(
        date: NaiveDate,
        category_id: i64,
        recipient: SavingsInterestIncomeRecipient,
    ) -> SavingsInterestIncome {
        SavingsInterestIncome {
            date,
            category_id,
            amount: Decimal::from_str("12.34").unwrap(),
            currency: Currency::Rub,
            comment: "Проценты за период".to_owned(),
            recipient,
        }
    }

    #[test]
    fn save_savings_interest_accrual_updates_details_without_financial_entries() {
        let (_directory, connection, savings_id, _, debit_card_id) =
            savings_interest_fixture(Some(Currency::Rub));
        let accrual_date = NaiveDate::from_ymd_opt(2026, 11, 25).unwrap();

        let result = save_savings_interest_accrual(
            &connection,
            savings_id,
            Some(accrual_date),
            InterestDestination::Other,
            None,
        )
        .unwrap();

        assert_eq!(result, None);
        let (stored_date, destination): (String, String) = connection
            .query_row(
                "SELECT interest_accrual_date, interest_destination FROM savings WHERE id = ?1",
                [savings_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(stored_date, "2026-11-25");
        assert_eq!(destination, "other");
        assert_eq!(savings_balance(&connection, savings_id), "500.75");
        assert_eq!(card_balance(&connection, debit_card_id), "1000");
        let income_count: i64 = connection
            .query_row("SELECT count(*) FROM incomes", [], |row| row.get(0))
            .unwrap();
        let transfer_count: i64 = connection
            .query_row("SELECT count(*) FROM transfers", [], |row| row.get(0))
            .unwrap();
        assert_eq!((income_count, transfer_count), (0, 0));
    }

    #[test]
    fn save_savings_interest_accrual_can_clear_the_reference_date() {
        let (_directory, connection, savings_id, _, _) =
            savings_interest_fixture(Some(Currency::Rub));

        let result = save_savings_interest_accrual(
            &connection,
            savings_id,
            None,
            InterestDestination::Other,
            None,
        )
        .unwrap();

        assert_eq!(result, None);
        let (stored_date, destination): (Option<String>, String) = connection
            .query_row(
                "SELECT interest_accrual_date, interest_destination FROM savings WHERE id = ?1",
                [savings_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(stored_date, None);
        assert_eq!(destination, "other");
    }

    #[test]
    fn save_savings_interest_accrual_creates_income_without_card() {
        let (_directory, connection, savings_id, category_id, debit_card_id) =
            savings_interest_fixture(Some(Currency::Rub));
        let income_date = NaiveDate::from_ymd_opt(2026, 11, 24).unwrap();

        let income_id = save_savings_interest_accrual(
            &connection,
            savings_id,
            Some(NaiveDate::from_ymd_opt(2026, 11, 25).unwrap()),
            InterestDestination::Withdraw,
            Some(savings_interest_income(
                income_date,
                category_id,
                SavingsInterestIncomeRecipient::WithoutCard,
            )),
        )
        .unwrap()
        .unwrap();

        let (stored_date, stored_category, amount, currency, comment, card_id): (
            String,
            i64,
            String,
            String,
            String,
            Option<i64>,
        ) = connection
            .query_row(
                "SELECT date, category_id, amount, currency, comment, payment_document_id
                 FROM incomes WHERE id = ?1",
                [income_id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            (
                stored_date,
                stored_category,
                amount,
                currency,
                comment,
                card_id
            ),
            (
                "2026-11-24".to_owned(),
                category_id,
                "12.34".to_owned(),
                "RUB".to_owned(),
                "Проценты за период".to_owned(),
                None
            )
        );
        assert_eq!(savings_balance(&connection, savings_id), "500.75");
        assert_eq!(card_balance(&connection, debit_card_id), "1000");
        let transfer_count: i64 = connection
            .query_row("SELECT count(*) FROM transfers", [], |row| row.get(0))
            .unwrap();
        assert_eq!(transfer_count, 0);
    }

    #[test]
    fn save_savings_interest_accrual_credits_selected_debit_card() {
        let (_directory, connection, savings_id, category_id, debit_card_id) =
            savings_interest_fixture(Some(Currency::Rub));

        let income_id = save_savings_interest_accrual(
            &connection,
            savings_id,
            Some(NaiveDate::from_ymd_opt(2026, 11, 25).unwrap()),
            InterestDestination::Withdraw,
            Some(savings_interest_income(
                NaiveDate::from_ymd_opt(2026, 11, 24).unwrap(),
                category_id,
                SavingsInterestIncomeRecipient::PaymentDocument(debit_card_id),
            )),
        )
        .unwrap()
        .unwrap();

        let stored_card_id: Option<i64> = connection
            .query_row(
                "SELECT payment_document_id FROM incomes WHERE id = ?1",
                [income_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(stored_card_id, Some(debit_card_id));
        assert_eq!(card_balance(&connection, debit_card_id), "1012.34");
        assert_eq!(savings_balance(&connection, savings_id), "500.75");
        let transfer_count: i64 = connection
            .query_row("SELECT count(*) FROM transfers", [], |row| row.get(0))
            .unwrap();
        assert_eq!(transfer_count, 0);
    }

    #[test]
    fn save_savings_interest_accrual_creates_income_and_top_up_for_savings() {
        let (_directory, connection, savings_id, category_id, debit_card_id) =
            savings_interest_fixture(Some(Currency::Rub));
        let income_date = NaiveDate::from_ymd_opt(2026, 11, 24).unwrap();

        let income_id = save_savings_interest_accrual(
            &connection,
            savings_id,
            Some(NaiveDate::from_ymd_opt(2026, 11, 25).unwrap()),
            InterestDestination::Withdraw,
            Some(savings_interest_income(
                income_date,
                category_id,
                SavingsInterestIncomeRecipient::Savings,
            )),
        )
        .unwrap()
        .unwrap();

        let income_date_text: String = connection
            .query_row(
                "SELECT date FROM incomes WHERE id = ?1",
                [income_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(income_date_text, "2026-11-24");
        let transfer: (String, String, String, String, i64, String, String) = connection
            .query_row(
                "SELECT operation_date, operation_type, source_kind, destination_kind,
                        destination_savings_id, amount, currency
                 FROM transfers",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            transfer,
            (
                "2026-11-24".to_owned(),
                "top_up".to_owned(),
                "external".to_owned(),
                "savings".to_owned(),
                savings_id,
                "12.34".to_owned(),
                "RUB".to_owned()
            )
        );
        assert_eq!(savings_balance(&connection, savings_id), "513.09");
        assert_eq!(card_balance(&connection, debit_card_id), "1000");
    }

    #[test]
    fn save_savings_interest_accrual_rejects_savings_without_currency_atomically() {
        let (_directory, connection, savings_id, category_id, _) = savings_interest_fixture(None);

        let result = save_savings_interest_accrual(
            &connection,
            savings_id,
            Some(NaiveDate::from_ymd_opt(2026, 11, 25).unwrap()),
            InterestDestination::Other,
            Some(savings_interest_income(
                NaiveDate::from_ymd_opt(2026, 11, 24).unwrap(),
                category_id,
                SavingsInterestIncomeRecipient::Savings,
            )),
        );

        assert!(matches!(
            result,
            Err(DbError::Domain(DomainError::TransferAccountCurrencyMissing))
        ));
        let (stored_date, destination): (String, String) = connection
            .query_row(
                "SELECT interest_accrual_date, interest_destination FROM savings WHERE id = ?1",
                [savings_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(
            (stored_date, destination),
            ("2026-10-10".into(), "reinvest".into())
        );
        assert_eq!(savings_balance(&connection, savings_id), "500.75");
        let (income_count, transfer_count): (i64, i64) = connection
            .query_row(
                "SELECT (SELECT count(*) FROM incomes), (SELECT count(*) FROM transfers)",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!((income_count, transfer_count), (0, 0));
    }

    #[test]
    fn save_savings_interest_accrual_rejects_currency_mismatch_atomically() {
        let (_directory, connection, savings_id, category_id, _) =
            savings_interest_fixture(Some(Currency::Usd));

        let result = save_savings_interest_accrual(
            &connection,
            savings_id,
            Some(NaiveDate::from_ymd_opt(2026, 11, 25).unwrap()),
            InterestDestination::Other,
            Some(savings_interest_income(
                NaiveDate::from_ymd_opt(2026, 11, 24).unwrap(),
                category_id,
                SavingsInterestIncomeRecipient::Savings,
            )),
        );

        assert!(matches!(
            result,
            Err(DbError::Domain(DomainError::TransferCurrencyMismatch))
        ));
        let (stored_date, destination): (String, String) = connection
            .query_row(
                "SELECT interest_accrual_date, interest_destination FROM savings WHERE id = ?1",
                [savings_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(
            (stored_date, destination),
            ("2026-10-10".into(), "reinvest".into())
        );
        assert_eq!(savings_balance(&connection, savings_id), "500.75");
        let (income_count, transfer_count): (i64, i64) = connection
            .query_row(
                "SELECT (SELECT count(*) FROM incomes), (SELECT count(*) FROM transfers)",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!((income_count, transfer_count), (0, 0));
    }

    #[test]
    fn save_savings_interest_accrual_rolls_back_income_and_transfer_if_balance_update_fails() {
        let (_directory, connection, savings_id, category_id, _) =
            savings_interest_fixture(Some(Currency::Rub));
        connection
            .execute_batch(
                "CREATE TRIGGER fail_savings_interest_balance
                 BEFORE UPDATE OF amount ON savings
                 BEGIN SELECT RAISE(ABORT, 'test failure'); END;",
            )
            .unwrap();

        let result = save_savings_interest_accrual(
            &connection,
            savings_id,
            Some(NaiveDate::from_ymd_opt(2026, 11, 25).unwrap()),
            InterestDestination::Other,
            Some(savings_interest_income(
                NaiveDate::from_ymd_opt(2026, 11, 24).unwrap(),
                category_id,
                SavingsInterestIncomeRecipient::Savings,
            )),
        );

        assert!(matches!(result, Err(DbError::Sqlite(_))));
        let (stored_date, destination): (String, String) = connection
            .query_row(
                "SELECT interest_accrual_date, interest_destination FROM savings WHERE id = ?1",
                [savings_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(
            (stored_date, destination),
            ("2026-10-10".into(), "reinvest".into())
        );
        assert_eq!(savings_balance(&connection, savings_id), "500.75");
        let (income_count, transfer_count): (i64, i64) = connection
            .query_row(
                "SELECT (SELECT count(*) FROM incomes), (SELECT count(*) FROM transfers)",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!((income_count, transfer_count), (0, 0));
    }

    #[test]
    fn save_next_payment_updates_fields_without_creating_an_expense() {
        let (_directory, connection, credit_card_id, _, _, _) = next_payment_fixture();
        let due_date = NaiveDate::from_ymd_opt(2027, 1, 10).unwrap();
        let amount = Decimal::from_str("250.75").unwrap();

        let expense_id =
            save_next_payment(&connection, credit_card_id, due_date, Some(amount), None).unwrap();

        assert_eq!(expense_id, None);
        let document = list_payment_documents(&connection, None, None, None)
            .unwrap()
            .into_iter()
            .find(|document| document.id == credit_card_id)
            .unwrap();
        assert_eq!(document.due_date, Some(due_date));
        assert_eq!(document.next_payment_amount, Some(amount));
        let expenses_count: i64 = connection
            .query_row("SELECT count(*) FROM expenses", [], |row| row.get(0))
            .unwrap();
        assert_eq!(expenses_count, 0);
    }

    #[test]
    fn save_next_payment_creates_expense_and_updates_selected_card_balance() {
        let (_directory, connection, credit_card_id, debit_card_id, category_id, place_id) =
            next_payment_fixture();
        let due_date = NaiveDate::from_ymd_opt(2027, 1, 10).unwrap();
        let expense_date = NaiveDate::from_ymd_opt(2027, 1, 9).unwrap();
        let expense = next_payment_expense(
            expense_date,
            category_id,
            Some(debit_card_id),
            Some(place_id),
        );

        let expense_id = save_next_payment(
            &connection,
            credit_card_id,
            due_date,
            Some(Decimal::from(400)),
            Some(expense),
        )
        .unwrap()
        .unwrap();

        let (stored_date, stored_amount, stored_category, stored_card, stored_place): (
            String,
            String,
            i64,
            Option<i64>,
            Option<i64>,
        ) = connection
            .query_row(
                "SELECT date, amount, category_id, payment_document_id, expense_place_id
                 FROM expenses WHERE id = ?1",
                [expense_id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(stored_date, expense_date.format("%Y-%m-%d").to_string());
        assert_eq!(stored_amount, "250.75");
        assert_eq!(stored_category, category_id);
        assert_eq!(stored_card, Some(debit_card_id));
        assert_eq!(stored_place, Some(place_id));
        assert_eq!(card_balance(&connection, debit_card_id), "1749.25");
        let document = list_payment_documents(&connection, None, None, None)
            .unwrap()
            .into_iter()
            .find(|document| document.id == credit_card_id)
            .unwrap();
        assert_eq!(document.next_payment_amount, Some(Decimal::from(400)));
    }

    #[test]
    fn save_next_payment_rolls_back_card_fields_when_expense_is_invalid() {
        let (_directory, connection, credit_card_id, debit_card_id, _, _) = next_payment_fixture();
        let new_due_date = NaiveDate::from_ymd_opt(2027, 1, 10).unwrap();
        let invalid_expense =
            next_payment_expense(new_due_date, i64::MAX, Some(debit_card_id), None);

        let result = save_next_payment(
            &connection,
            credit_card_id,
            new_due_date,
            Some(Decimal::from(250)),
            Some(invalid_expense),
        );

        assert!(matches!(result, Err(DbError::CategoryUnavailable)));
        let document = list_payment_documents(&connection, None, None, None)
            .unwrap()
            .into_iter()
            .find(|document| document.id == credit_card_id)
            .unwrap();
        assert_eq!(document.due_date, NaiveDate::from_ymd_opt(2026, 12, 10));
        assert_eq!(document.next_payment_amount, None);
        assert_eq!(card_balance(&connection, debit_card_id), "2000");
        let expenses_count: i64 = connection
            .query_row("SELECT count(*) FROM expenses", [], |row| row.get(0))
            .unwrap();
        assert_eq!(expenses_count, 0);
    }

    #[test]
    fn save_next_payment_rolls_back_balance_when_expense_insert_fails() {
        let (_directory, connection, credit_card_id, debit_card_id, category_id, place_id) =
            next_payment_fixture();
        connection
            .execute_batch(
                "CREATE TRIGGER reject_test_expense BEFORE INSERT ON expenses
             BEGIN SELECT RAISE(ABORT, 'expense write failed'); END;",
            )
            .unwrap();
        let date = NaiveDate::from_ymd_opt(2027, 1, 10).unwrap();
        let expense = next_payment_expense(date, category_id, Some(debit_card_id), Some(place_id));

        assert!(save_next_payment(
            &connection,
            credit_card_id,
            date,
            Some(Decimal::from(400)),
            Some(expense)
        )
        .is_err());

        assert_eq!(card_balance(&connection, debit_card_id), "2000");
        let document = list_payment_documents(&connection, None, None, None)
            .unwrap()
            .into_iter()
            .find(|document| document.id == credit_card_id)
            .unwrap();
        assert_eq!(document.due_date, NaiveDate::from_ymd_opt(2026, 12, 10));
        assert_eq!(document.next_payment_amount, None);
    }

    fn create_legacy_database(path: &std::path::Path, version: i64) -> Connection {
        let mut connection = Connection::open(path).unwrap();
        let transaction = connection.transaction().unwrap();
        transaction
            .execute_batch(
                "CREATE TABLE schema_migrations (
                    version INTEGER PRIMARY KEY NOT NULL,
                    applied_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
                );",
            )
            .unwrap();

        for migration in MIGRATIONS
            .iter()
            .filter(|migration| migration.version <= version)
        {
            transaction.execute_batch(migration.sql).unwrap();
            transaction
                .execute(
                    "INSERT INTO schema_migrations (version) VALUES (?1)",
                    [migration.version],
                )
                .unwrap();

            match migration.version {
                1 => {
                    transaction
                        .execute(
                            "INSERT INTO app_settings (key, value) VALUES ('theme', 'dark')",
                            [],
                        )
                        .unwrap();
                }
                2 => {
                    transaction
                        .execute_batch(
                            "INSERT INTO banks (id, name, comment) VALUES (1, 'Банк Альфа', 'основной');
                             INSERT INTO income_categories (id, name, is_active)
                                VALUES (1, 'Зарплата', 0);
                             INSERT INTO expense_categories (id, name) VALUES (1, 'Дом');
                             INSERT INTO incomes (id, date, category_id, amount, currency, comment)
                                VALUES (1, '2024-01-02', 1, '1234.5600', 'USD', 'проверка дохода');
                             INSERT INTO expenses (id, date, category_id, amount, currency, comment)
                                VALUES (1, '2024-02-03', 1, '98.0700', 'RUB', 'проверка расхода');",
                        )
                        .unwrap();
                }
                3 => {
                    transaction
                        .execute_batch(
                            "INSERT INTO savings (
                                id, bank_id, title, amount, base_rate, term_type,
                                interest_destination, is_active
                             ) VALUES (
                                1, 1, 'Резерв', '999.0100', '5.00', 'unlimited', 'withdraw', 0
                             );",
                        )
                        .unwrap();
                }
                4..=15 => {}
                _ => unreachable!(),
            }
        }

        transaction.commit().unwrap();
        connection
    }

    fn migration_backup_count(directory: &std::path::Path) -> usize {
        std::fs::read_dir(directory)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("data.before-migration-v17-")
            })
            .count()
    }

    #[test]
    fn expense_place_crud_preserves_multiline_comments_and_rejects_empty_names() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();

        assert!(list_expense_places(&connection).unwrap().is_empty());
        assert!(matches!(
            save_expense_place(&connection, None, "  ", None),
            Err(DbError::EmptyName)
        ));

        let id = save_expense_place(
            &connection,
            None,
            "  Кофейня  ",
            Some("Первая строка\nВторая строка\n"),
        )
        .unwrap();
        assert_eq!(
            list_expense_places(&connection).unwrap(),
            [ExpensePlace {
                id,
                name: "Кофейня".to_owned(),
                comment: Some("Первая строка\nВторая строка\n".to_owned()),
            }]
        );

        assert_eq!(
            save_expense_place(&connection, Some(id), "Кофе", None).unwrap(),
            id
        );
        assert_eq!(
            list_expense_places(&connection).unwrap(),
            [ExpensePlace {
                id,
                name: "Кофе".to_owned(),
                comment: None,
            }]
        );

        delete_expense_place(&connection, id).unwrap();
        assert!(list_expense_places(&connection).unwrap().is_empty());
        assert!(delete_expense_place(&connection, id).is_err());
    }

    #[test]
    fn price_crud_filters_inclusively_and_restricts_place_deletion() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        let place_id = save_expense_place(&connection, None, "Магазин", None).unwrap();
        let other_place_id = save_expense_place(&connection, None, "Рынок", None).unwrap();
        let first_date = NaiveDate::from_ymd_opt(2026, 1, 10).unwrap();
        let middle_date = NaiveDate::from_ymd_opt(2026, 1, 11).unwrap();
        let last_date = NaiveDate::from_ymd_opt(2026, 1, 12).unwrap();
        let id = save_price(
            &connection,
            None,
            "  Молоко  ",
            middle_date,
            Decimal::from_str("123456789012345.123456789012").unwrap(),
            Currency::Rub,
            place_id,
        )
        .unwrap();
        save_price(
            &connection,
            None,
            "Хлеб",
            first_date,
            Decimal::from(20),
            Currency::Usd,
            other_place_id,
        )
        .unwrap();

        let rows = list_prices(
            &connection,
            PriceFilter {
                currency: Some(Currency::Rub),
                expense_place_id: Some(place_id),
                date_from: Some(first_date),
                date_to: Some(last_date),
                search: String::new(),
            },
        )
        .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, id);
        assert_eq!(rows[0].name, "Молоко");
        assert_eq!(rows[0].amount.to_string(), "123456789012345.123456789012");
        assert_eq!(rows[0].expense_place_name, "Магазин");

        let by_name = list_prices(
            &connection,
            PriceFilter {
                search: "мол".to_owned(),
                ..PriceFilter::default()
            },
        )
        .unwrap();
        assert_eq!(by_name.len(), 1);
        assert_eq!(by_name[0].name, "Молоко");

        let by_place = list_prices(
            &connection,
            PriceFilter {
                search: "РЫН".to_owned(),
                ..PriceFilter::default()
            },
        )
        .unwrap();
        assert_eq!(by_place.len(), 1);
        assert_eq!(by_place[0].name, "Хлеб");

        let no_match = list_prices(
            &connection,
            PriceFilter {
                currency: Some(Currency::Rub),
                search: "Хлеб".to_owned(),
                ..PriceFilter::default()
            },
        )
        .unwrap();
        assert!(no_match.is_empty());
        assert!(matches!(
            delete_expense_place(&connection, place_id),
            Err(DbError::EntityInUse)
        ));

        save_price(
            &connection,
            Some(id),
            "Кефир",
            last_date,
            Decimal::new(755, 2),
            Currency::Usd,
            other_place_id,
        )
        .unwrap();
        let updated = list_prices(&connection, PriceFilter::default()).unwrap();
        assert!(updated
            .iter()
            .any(|row| row.id == id && row.name == "Кефир"));
        assert!(matches!(
            save_price(
                &connection,
                None,
                "Некорректная ссылка",
                middle_date,
                Decimal::ONE,
                Currency::Rub,
                i64::MAX,
            ),
            Err(DbError::PriceExpensePlaceUnavailable)
        ));
        assert!(matches!(delete_price(&connection, id), Ok(())));
        assert!(list_prices(&connection, PriceFilter::default())
            .unwrap()
            .iter()
            .all(|row| row.id != id));
    }

    #[test]
    fn list_price_names_returns_sorted_unique_non_empty_names() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        let place_id = save_expense_place(&connection, None, "Магазин", None).unwrap();
        let date = NaiveDate::from_ymd_opt(2026, 1, 10).unwrap();
        assert!(list_price_names(&connection).unwrap().is_empty());

        for name in ["Молоко", "Хлеб", "Молоко"] {
            save_price(
                &connection,
                None,
                name,
                date,
                Decimal::ONE,
                Currency::Rub,
                place_id,
            )
            .unwrap();
        }
        assert_eq!(list_price_names(&connection).unwrap(), ["Молоко", "Хлеб"]);

        let bread = list_prices(&connection, PriceFilter::default())
            .unwrap()
            .into_iter()
            .find(|price| price.name == "Хлеб")
            .unwrap();
        save_price(
            &connection,
            Some(bread.id),
            "Кефир",
            date,
            Decimal::ONE,
            Currency::Rub,
            place_id,
        )
        .unwrap();
        assert_eq!(list_price_names(&connection).unwrap(), ["Кефир", "Молоко"]);
    }

    #[test]
    fn expense_place_delete_is_rejected_when_an_expense_references_it() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        let category_id = save_category(
            &connection,
            TransactionKind::Expense,
            None,
            "Продукты",
            None,
            true,
            Some(false),
        )
        .unwrap();
        let expense_id = save_transaction(
            &connection,
            TransactionKind::Expense,
            None,
            NaiveDate::from_ymd_opt(2026, 11, 21).unwrap(),
            category_id,
            Decimal::ONE,
            Currency::Rub,
            "Покупка",
        )
        .unwrap();
        let place_id = save_expense_place(&connection, None, "Магазин", None).unwrap();
        connection
            .execute(
                "UPDATE expenses SET expense_place_id = ?1 WHERE id = ?2",
                rusqlite::params![place_id, expense_id],
            )
            .unwrap();

        assert!(matches!(
            delete_expense_place(&connection, place_id),
            Err(DbError::EntityInUse)
        ));
        assert_eq!(list_expense_places(&connection).unwrap().len(), 1);
    }

    #[test]
    fn initialize_migrates_supported_versions_and_preserves_backup_and_data() {
        for version in 1..=14 {
            let directory = tempfile::tempdir().unwrap();
            let database_path = directory.path().join("data.db");
            drop(create_legacy_database(&database_path, version));

            let connection = initialize(&database_path).unwrap();
            let latest_version = connection
                .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
                    row.get::<_, i64>(0)
                })
                .unwrap();
            assert_eq!(latest_version, MIGRATIONS.last().unwrap().version);

            let income_count = connection
                .query_row("SELECT COUNT(*) FROM incomes", [], |row| {
                    row.get::<_, i64>(0)
                })
                .unwrap();
            assert_eq!(income_count, i64::from(version >= 2));
            if version >= 2 {
                let income = connection
                    .query_row(
                        "SELECT date, amount, currency, comment FROM incomes WHERE id = 1",
                        [],
                        |row| {
                            Ok((
                                row.get::<_, String>(0)?,
                                row.get::<_, String>(1)?,
                                row.get::<_, String>(2)?,
                                row.get::<_, String>(3)?,
                            ))
                        },
                    )
                    .unwrap();
                assert_eq!(
                    income,
                    (
                        "2024-01-02".into(),
                        "1234.5600".into(),
                        "USD".into(),
                        "проверка дохода".into()
                    )
                );

                let bank = connection
                    .query_row("SELECT name, comment FROM banks WHERE id = 1", [], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                    })
                    .unwrap();
                assert_eq!(bank, ("Банк Альфа".into(), "основной".into()));

                let income_category = connection
                    .query_row(
                        "SELECT name, is_active FROM income_categories WHERE id = 1",
                        [],
                        |row| Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?)),
                    )
                    .unwrap();
                assert_eq!(income_category, ("Зарплата".into(), false));

                let expense_category = connection
                    .query_row(
                        "SELECT name FROM expense_categories WHERE id = 1",
                        [],
                        |row| row.get::<_, String>(0),
                    )
                    .unwrap();
                assert_eq!(expense_category, "Дом");

                let expense = connection
                    .query_row(
                        "SELECT date, amount, currency, comment FROM expenses WHERE id = 1",
                        [],
                        |row| {
                            Ok((
                                row.get::<_, String>(0)?,
                                row.get::<_, String>(1)?,
                                row.get::<_, String>(2)?,
                                row.get::<_, String>(3)?,
                            ))
                        },
                    )
                    .unwrap();
                assert_eq!(
                    expense,
                    (
                        "2024-02-03".into(),
                        "98.0700".into(),
                        "RUB".into(),
                        "проверка расхода".into()
                    )
                );
                let expense_card_state = connection
                    .query_row(
                        "SELECT payment_document_id, affects_deposit_rate,
                                payment_document_balance_applied, expense_place_id
                         FROM expenses WHERE id = 1",
                        [],
                        |row| {
                            Ok((
                                row.get::<_, Option<i64>>(0)?,
                                row.get::<_, bool>(1)?,
                                row.get::<_, bool>(2)?,
                                row.get::<_, Option<i64>>(3)?,
                            ))
                        },
                    )
                    .unwrap();
                assert_eq!(expense_card_state, (None, false, false, None));
            }

            let savings_count = connection
                .query_row("SELECT COUNT(*) FROM savings", [], |row| {
                    row.get::<_, i64>(0)
                })
                .unwrap();
            assert_eq!(savings_count, i64::from(version >= 3));
            if version >= 3 {
                let savings = connection
                    .query_row(
                        "SELECT title, amount, base_rate, term_type, interest_destination, is_active
                         FROM savings WHERE id = 1",
                        [],
                        |row| {
                            Ok((
                                row.get::<_, String>(0)?,
                                row.get::<_, String>(1)?,
                                row.get::<_, String>(2)?,
                                row.get::<_, String>(3)?,
                                row.get::<_, String>(4)?,
                                row.get::<_, bool>(5)?,
                            ))
                        },
                    )
                    .unwrap();
                assert_eq!(
                    savings,
                    (
                        "Резерв".into(),
                        "999.0100".into(),
                        "5.00".into(),
                        "unlimited".into(),
                        "withdraw".into(),
                        false
                    )
                );
            }
            drop(connection);

            let backup_path = std::fs::read_dir(directory.path())
                .unwrap()
                .filter_map(Result::ok)
                .find(|entry| {
                    entry
                        .file_name()
                        .to_string_lossy()
                        .starts_with("data.before-migration-v17-")
                })
                .expect("upgrade should create a backup")
                .path();
            let backup = Connection::open(backup_path).unwrap();
            let backup_version = backup
                .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
                    row.get::<_, i64>(0)
                })
                .unwrap();
            assert_eq!(backup_version, version);
            let setting = backup
                .query_row(
                    "SELECT value FROM app_settings WHERE key = 'theme'",
                    [],
                    |row| row.get::<_, String>(0),
                )
                .unwrap();
            assert_eq!(setting, "dark");
            if version >= 2 {
                let amount = backup
                    .query_row("SELECT amount FROM incomes WHERE id = 1", [], |row| {
                        row.get::<_, String>(0)
                    })
                    .unwrap();
                assert_eq!(amount, "1234.5600");
            }
            if version >= 3 {
                let amount = backup
                    .query_row("SELECT amount FROM savings WHERE id = 1", [], |row| {
                        row.get::<_, String>(0)
                    })
                    .unwrap();
                assert_eq!(amount, "999.0100");
            }
            drop(backup);

            assert_eq!(migration_backup_count(directory.path()), 1);
            drop(initialize(&database_path).unwrap());
            assert_eq!(migration_backup_count(directory.path()), 1);
        }
    }

    #[test]
    fn migration_v11_supports_optional_payment_document_names_and_expense_places() {
        let directory = tempfile::tempdir().unwrap();
        let database_path = directory.path().join("data.db");
        let connection = initialize(&database_path).unwrap();

        let bank_id = save_bank(&connection, None, "Банк", "").unwrap();
        let card_id =
            save_payment_document(&connection, None, &payment_document_details(bank_id)).unwrap();
        let card_name = connection
            .query_row(
                "SELECT name FROM payment_documents WHERE id = ?1",
                [card_id],
                |row| row.get::<_, Option<String>>(0),
            )
            .unwrap();
        assert_eq!(card_name, None);

        connection
            .execute(
                "UPDATE payment_documents SET name = 'Основная карта' WHERE id = ?1",
                [card_id],
            )
            .unwrap();
        let named_card = connection
            .query_row(
                "SELECT name FROM payment_documents WHERE id = ?1",
                [card_id],
                |row| row.get::<_, Option<String>>(0),
            )
            .unwrap();
        assert_eq!(named_card.as_deref(), Some("Основная карта"));
        assert!(connection
            .execute(
                "UPDATE payment_documents SET name = '  ' WHERE id = ?1",
                [card_id],
            )
            .is_err());

        let category_id = connection
            .execute(
                "INSERT INTO expense_categories (name) VALUES ('Продукты')",
                [],
            )
            .map(|_| connection.last_insert_rowid())
            .unwrap();
        let place_id = connection
            .execute("INSERT INTO expense_places (name) VALUES ('Магазин')", [])
            .map(|_| connection.last_insert_rowid())
            .unwrap();
        let place_comment = connection
            .query_row(
                "SELECT comment FROM expense_places WHERE id = ?1",
                [place_id],
                |row| row.get::<_, Option<String>>(0),
            )
            .unwrap();
        assert_eq!(place_comment, None);
        assert!(connection
            .execute("INSERT INTO expense_places (name) VALUES ('  ')", [])
            .is_err());
        assert!(connection
            .execute("INSERT INTO expense_places (name) VALUES (NULL)", [])
            .is_err());

        connection
            .execute(
                "INSERT INTO expenses (date, category_id, amount, currency, comment)
                 VALUES ('2024-01-01', ?1, '12.34', 'RUB', '')",
                [category_id],
            )
            .unwrap();
        let expense_id = connection.last_insert_rowid();
        let unassigned_place = connection
            .query_row(
                "SELECT expense_place_id FROM expenses WHERE id = ?1",
                [expense_id],
                |row| row.get::<_, Option<i64>>(0),
            )
            .unwrap();
        assert_eq!(unassigned_place, None);

        assert!(connection
            .execute(
                "UPDATE expenses SET expense_place_id = 9999 WHERE id = ?1",
                [expense_id],
            )
            .is_err());
        connection
            .execute(
                "UPDATE expenses SET expense_place_id = ?1 WHERE id = ?2",
                rusqlite::params![place_id, expense_id],
            )
            .unwrap();
        assert!(connection
            .execute("DELETE FROM expense_places WHERE id = ?1", [place_id])
            .is_err());
    }

    #[test]
    fn migrating_legacy_expense_with_debit_card_does_not_change_balance() {
        let directory = tempfile::tempdir().unwrap();
        let database_path = directory.path().join("data.db");
        let legacy = create_legacy_database(&database_path, 9);
        let bank_id = 1;
        legacy
            .execute(
                "INSERT INTO payment_documents (
                    bank_id, payment_system, card_type, amount, currency
                 ) VALUES (?1, 'MasterCard', 'debit', '200', 'RUB')",
                [bank_id],
            )
            .unwrap();
        let card_id = legacy.last_insert_rowid();
        legacy
            .execute(
                "UPDATE expenses SET payment_document_id = ?1 WHERE id = 1",
                [card_id],
            )
            .unwrap();
        drop(legacy);

        let database = initialize(&database_path).unwrap();
        let expenses = list_transactions(
            &database,
            TransactionKind::Expense,
            None,
            None,
            None,
            None,
            "",
        )
        .unwrap();
        assert_eq!(expenses.len(), 1);
        assert_eq!(expenses[0].payment_document_id, Some(card_id));
        assert!(!expenses[0].payment_document_balance_applied);
        let migrated_card = list_payment_documents(&database, None, None, None)
            .unwrap()
            .into_iter()
            .find(|card| card.id == card_id)
            .unwrap();
        assert_eq!(migrated_card.amount, Decimal::from(200));
        assert_eq!(migrated_card.name, None);

        super::delete_transaction(&database, TransactionKind::Expense, expenses[0].id).unwrap();
        assert_eq!(
            list_payment_documents(&database, None, None, None)
                .unwrap()
                .iter()
                .find(|card| card.id == card_id)
                .unwrap()
                .amount,
            Decimal::from(200)
        );
    }

    #[test]
    fn initialize_does_not_modify_unrecognized_unversioned_database() {
        let directory = tempfile::tempdir().unwrap();
        let database_path = directory.path().join("data.db");
        let connection = Connection::open(&database_path).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE legacy_records (value TEXT NOT NULL);
                 INSERT INTO legacy_records (value) VALUES ('keep me');",
            )
            .unwrap();
        drop(connection);

        assert!(matches!(
            initialize(&database_path),
            Err(DbError::UnrecognizedSchema)
        ));

        let connection = Connection::open(&database_path).unwrap();
        let value = connection
            .query_row("SELECT value FROM legacy_records", [], |row| {
                row.get::<_, String>(0)
            })
            .unwrap();
        let migration_table_count = connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'schema_migrations'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap();
        assert_eq!(value, "keep me");
        assert_eq!(migration_table_count, 0);
    }

    #[test]
    fn initialize_does_not_modify_database_with_incomplete_migration_history() {
        let directory = tempfile::tempdir().unwrap();
        let database_path = directory.path().join("data.db");
        let connection = Connection::open(&database_path).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE schema_migrations (
                    version INTEGER PRIMARY KEY NOT NULL,
                    applied_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
                 );
                 INSERT INTO schema_migrations (version) VALUES (1), (3);
                 CREATE TABLE app_settings (key TEXT PRIMARY KEY NOT NULL, value TEXT NOT NULL);
                 INSERT INTO app_settings (key, value) VALUES ('theme', 'dark');",
            )
            .unwrap();
        drop(connection);

        assert!(matches!(
            initialize(&database_path),
            Err(DbError::InvalidMigrationHistory)
        ));

        let connection = Connection::open(&database_path).unwrap();
        let setting = connection
            .query_row(
                "SELECT value FROM app_settings WHERE key = 'theme'",
                [],
                |row| row.get::<_, String>(0),
            )
            .unwrap();
        let migration_count = connection
            .query_row("SELECT COUNT(*) FROM schema_migrations", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap();
        let banks_table_count = connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'banks'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap();
        assert_eq!(setting, "dark");
        assert_eq!(migration_count, 2);
        assert_eq!(banks_table_count, 0);
        assert_eq!(migration_backup_count(directory.path()), 0);
    }

    #[test]
    fn initialize_rolls_back_failed_migration_and_keeps_backup() {
        let directory = tempfile::tempdir().unwrap();
        let database_path = directory.path().join("data.db");
        let connection = create_legacy_database(&database_path, 1);
        connection
            .execute_batch(
                "CREATE TABLE savings (marker TEXT NOT NULL);
                 INSERT INTO savings (marker) VALUES ('preserve');",
            )
            .unwrap();
        drop(connection);

        assert!(initialize(&database_path).is_err());

        let connection = Connection::open(&database_path).unwrap();
        let schema_version = connection
            .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap();
        let marker = connection
            .query_row("SELECT marker FROM savings", [], |row| {
                row.get::<_, String>(0)
            })
            .unwrap();
        let banks_table_count = connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'banks'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap();
        assert_eq!(schema_version, 1);
        assert_eq!(marker, "preserve");
        assert_eq!(banks_table_count, 0);
        assert_eq!(migration_backup_count(directory.path()), 1);
    }

    #[test]
    fn initialize_applies_migration_and_creates_settings_table() {
        let directory = tempfile::tempdir().unwrap();
        let database_path = directory.path().join("data.db");
        let connection = initialize(&database_path).unwrap();

        let table_count = connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'app_settings'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap();

        assert_eq!(table_count, 1);
        let schema_version = connection
            .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap();
        assert_eq!(schema_version, MIGRATIONS.last().unwrap().version);
    }

    #[test]
    fn migration_v9_preserves_existing_savings_without_assuming_currency() {
        let directory = tempfile::tempdir().unwrap();
        let database_path = directory.path().join("data.db");
        drop(create_legacy_database(&database_path, 8));

        let connection = initialize(&database_path).unwrap();
        let savings = list_savings(&connection, None, None, "").unwrap();
        let backup_version = std::fs::read_dir(directory.path())
            .unwrap()
            .filter_map(Result::ok)
            .find(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("data.before-migration-v17-")
            })
            .map(|entry| Connection::open(entry.path()).unwrap())
            .map(|backup| {
                backup
                    .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
                        row.get::<_, i64>(0)
                    })
                    .unwrap()
            });

        assert_eq!(savings.len(), 1);
        assert_eq!(savings[0].currency, None);
        assert_eq!(backup_version, Some(8));
    }

    #[test]
    fn migration_v15_preserves_savings_fields_links_triggers_and_foreign_keys() {
        let directory = tempfile::tempdir().unwrap();
        let database_path = directory.path().join("data.db");
        let legacy = create_legacy_database(&database_path, 14);
        legacy
            .execute_batch(
                "UPDATE savings
                 SET rate_after_threshold = '6.25', threshold_amount = '1000.50',
                     term_type = 'limited', term_end_date = '2028-01-31',
                     interest_destination = 'withdraw', is_active = 0,
                     opened_date = '2024-01-02', interest_accrual_date = '2024-02-02',
                     currency = 'RUB'
                 WHERE id = 1;
                 INSERT INTO savings (
                     id, bank_id, title, amount, base_rate, term_type,
                     interest_destination, is_active, currency
                 ) VALUES (
                     2, 1, 'Второй резерв', '2000.000', '6.25',
                     'unlimited', 'reinvest', 1, 'RUB'
                 );
                 INSERT INTO payment_documents (
                     id, bank_id, payment_system, card_type, amount, currency,
                     affects_deposit_rate, min_monthly_spend
                 ) VALUES (9, 1, 'VISA', 'debit', '500', 'RUB', 1, '100');
                 INSERT INTO document_rate_links (id, document_id, savings_id)
                 VALUES (17, 9, 1);
                 INSERT INTO transfers (
                     id, operation_date, operation_type, source_kind, destination_kind,
                     destination_savings_id, amount, currency, comment, created_at
                 ) VALUES (
                     31, '2026-01-02', 'top_up', 'external', 'savings',
                     1, '50', 'RUB', 'Пополнение', '2026-01-02T10:00:00Z'
                 );
                 INSERT INTO transfers (
                     id, operation_date, operation_type, source_kind, source_savings_id,
                     destination_kind, destination_savings_id, amount, currency, comment,
                     created_at
                 ) VALUES (
                     32, '2026-01-03', 'transfer', 'savings', 1,
                     'savings', 2, '20', 'RUB', 'Между счетами', '2026-01-03T10:00:00Z'
                 );",
            )
            .unwrap();
        drop(legacy);

        let database = initialize(&database_path).unwrap();
        let mut statement = database
            .prepare(
                "SELECT id, bank_id, title, amount, base_rate, rate_after_threshold,
                        threshold_amount, term_type, term_end_date, interest_destination,
                        is_active, opened_date, interest_accrual_date, currency
                 FROM savings ORDER BY id",
            )
            .unwrap();
        let savings_rows = statement
            .query_map([], |row| {
                Ok((
                    (
                        row.get::<_, i64>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, Option<String>>(5)?,
                        row.get::<_, Option<String>>(6)?,
                    ),
                    (
                        row.get::<_, String>(7)?,
                        row.get::<_, Option<String>>(8)?,
                        row.get::<_, String>(9)?,
                        row.get::<_, bool>(10)?,
                        row.get::<_, Option<String>>(11)?,
                        row.get::<_, Option<String>>(12)?,
                        row.get::<_, Option<String>>(13)?,
                    ),
                ))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        drop(statement);
        assert_eq!(
            savings_rows,
            vec![
                (
                    (
                        1,
                        1,
                        "Резерв".to_owned(),
                        "999.0100".to_owned(),
                        "5.00".to_owned(),
                        Some("6.25".to_owned()),
                        Some("1000.50".to_owned()),
                    ),
                    (
                        "limited".to_owned(),
                        Some("2028-01-31".to_owned()),
                        "withdraw".to_owned(),
                        false,
                        Some("2024-01-02".to_owned()),
                        Some("2024-02-02".to_owned()),
                        Some("RUB".to_owned()),
                    ),
                ),
                (
                    (
                        2,
                        1,
                        "Второй резерв".to_owned(),
                        "2000.000".to_owned(),
                        "6.25".to_owned(),
                        None,
                        None,
                    ),
                    (
                        "unlimited".to_owned(),
                        None,
                        "reinvest".to_owned(),
                        true,
                        None,
                        None,
                        Some("RUB".to_owned()),
                    ),
                ),
            ]
        );

        let mut statement = database
            .prepare(
                "SELECT type, name FROM sqlite_master
                 WHERE tbl_name = 'savings' AND type IN ('index', 'trigger')
                 ORDER BY type, name",
            )
            .unwrap();
        let savings_schema_objects = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        drop(statement);
        assert_eq!(
            savings_schema_objects,
            vec![
                (
                    "index".to_owned(),
                    "savings_bank_active_title_idx".to_owned()
                ),
                ("index".to_owned(), "savings_currency_idx".to_owned()),
                ("trigger".to_owned(), "savings_bank_update".to_owned()),
                (
                    "trigger".to_owned(),
                    "transfers_preserve_savings_currency".to_owned()
                ),
            ]
        );

        let rate_link = database
            .query_row(
                "SELECT document_id, savings_id FROM document_rate_links WHERE id = 17",
                [],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
            )
            .unwrap();
        assert_eq!(rate_link, (9, 1));
        let transfer_links = database
            .prepare(
                "SELECT id, source_savings_id, destination_savings_id
                 FROM transfers ORDER BY id",
            )
            .unwrap()
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, Option<i64>>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                ))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            transfer_links,
            vec![(31, None, Some(1)), (32, Some(1), Some(2))]
        );

        let foreign_key_violations = database
            .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap();
        assert_eq!(foreign_key_violations, 0);

        database
            .execute(
                "INSERT INTO banks (id, name, comment) VALUES (2, 'Другой банк', '')",
                [],
            )
            .unwrap();
        assert!(database
            .execute("UPDATE savings SET bank_id = 2 WHERE id = 1", [])
            .is_err());
        assert!(database
            .execute("UPDATE savings SET currency = 'USD' WHERE id = 1", [])
            .is_err());

        let backup_path = std::fs::read_dir(directory.path())
            .unwrap()
            .filter_map(Result::ok)
            .find(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("data.before-migration-v17-")
            })
            .expect("upgrade from V14 should create a backup")
            .path();
        let backup = Connection::open(backup_path).unwrap();
        let backup_version = backup
            .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap();
        assert_eq!(backup_version, 14);
        assert_eq!(migration_backup_count(directory.path()), 1);

        drop(database);
        drop(initialize(&database_path).unwrap());
        assert_eq!(migration_backup_count(directory.path()), 1);
    }

    #[test]
    fn initialize_is_idempotent_and_enables_foreign_keys() {
        let directory = tempfile::tempdir().unwrap();
        let database_path = directory.path().join("data.db");
        drop(initialize(&database_path).unwrap());
        let connection = initialize(&database_path).unwrap();

        let migration_count = connection
            .query_row("SELECT COUNT(*) FROM schema_migrations", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap();
        let foreign_keys_enabled = connection
            .query_row("PRAGMA foreign_keys", [], |row| row.get::<_, i64>(0))
            .unwrap();

        assert_eq!(migration_count, MIGRATIONS.len() as i64);
        assert_eq!(foreign_keys_enabled, 1);
    }

    fn category_hierarchy_counts(connection: &Connection, table: &str) -> (i64, i64, i64) {
        connection
            .query_row(
                &format!(
                    "SELECT
                        (SELECT COUNT(*) FROM {table} WHERE parent_id IS NULL),
                        (SELECT COUNT(*) FROM {table} AS root
                         WHERE root.parent_id IS NULL AND EXISTS (
                             SELECT 1 FROM {table} AS child WHERE child.parent_id = root.id
                         )),
                        (SELECT COUNT(*) FROM {table} AS root
                         WHERE root.parent_id IS NULL AND EXISTS (
                             SELECT 1 FROM {table} AS child
                             JOIN {table} AS grandchild ON grandchild.parent_id = child.id
                             WHERE child.parent_id = root.id
                         ))"
                ),
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap()
    }

    fn stored_category_paths(categories: &[Category]) -> BTreeSet<Vec<String>> {
        let categories_by_id: HashMap<_, _> = categories
            .iter()
            .map(|category| (category.id, category))
            .collect();
        categories
            .iter()
            .map(|category| {
                let mut path = vec![category.name.clone()];
                let mut current = category;
                while let Some(parent_id) = current.parent_id {
                    current = categories_by_id
                        .get(&parent_id)
                        .copied()
                        .expect("a category parent must be present in the listing");
                    path.push(current.name.clone());
                }
                path.reverse();
                path
            })
            .collect()
    }

    fn seed_category_paths(categories: &[CategorySeed]) -> BTreeSet<Vec<String>> {
        fn collect_paths(
            categories: &[CategorySeed],
            path: &mut Vec<String>,
            paths: &mut BTreeSet<Vec<String>>,
        ) {
            for category in categories {
                path.push(category.name.to_owned());
                paths.insert(path.clone());
                collect_paths(category.children, path, paths);
                let _ = path.pop();
            }
        }

        let mut paths = BTreeSet::new();
        collect_paths(categories, &mut Vec::new(), &mut paths);
        paths
    }

    #[test]
    fn initialize_seeds_default_category_hierarchies_only_once() {
        let directory = tempfile::tempdir().unwrap();
        let database_path = directory.path().join("data.db");
        let connection = initialize(&database_path).unwrap();

        assert_eq!(
            category_hierarchy_counts(&connection, "income_categories"),
            (5, 3, 0)
        );
        assert_eq!(
            category_hierarchy_counts(&connection, "expense_categories"),
            (30, 20, 15)
        );
        assert_eq!(
            stored_category_paths(
                &list_categories(&connection, TransactionKind::Income, true).unwrap()
            ),
            seed_category_paths(INCOME_CATEGORY_SEED)
        );
        assert_eq!(
            stored_category_paths(
                &list_categories(&connection, TransactionKind::Expense, true).unwrap()
            ),
            seed_category_paths(EXPENSE_CATEGORY_SEED)
        );

        drop(connection);
        let connection = initialize(&database_path).unwrap();

        assert_eq!(
            category_hierarchy_counts(&connection, "income_categories"),
            (5, 3, 0)
        );
        assert_eq!(
            category_hierarchy_counts(&connection, "expense_categories"),
            (30, 20, 15)
        );

        drop(connection);
        let connection = Connection::open(&database_path).unwrap();
        connection
            .execute_batch(
                "PRAGMA foreign_keys = OFF;
                 DELETE FROM incomes;
                 DELETE FROM expenses;
                 DELETE FROM income_categories;
                 DELETE FROM expense_categories;",
            )
            .unwrap();
        drop(connection);

        let connection = initialize(&database_path).unwrap();
        assert_eq!(
            category_hierarchy_counts(&connection, "income_categories"),
            (0, 0, 0)
        );
        assert_eq!(
            category_hierarchy_counts(&connection, "expense_categories"),
            (0, 0, 0)
        );
    }

    #[test]
    fn currency_directory_seeds_rub_as_primary_and_usd_without_an_assumed_rate() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();

        assert_eq!(
            list_currencies(&connection).unwrap(),
            vec![
                CurrencyDefinition {
                    code: "RUB".to_owned(),
                    name: "Российский рубль".to_owned(),
                    is_primary: true,
                    rate_to_primary: None,
                    rate_date: None,
                },
                CurrencyDefinition {
                    code: "USD".to_owned(),
                    name: "Доллар США".to_owned(),
                    is_primary: false,
                    rate_to_primary: None,
                    rate_date: None,
                },
            ]
        );
    }

    #[test]
    fn delete_currency_removes_unused_non_primary_currency() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        add_currency(&connection, "EUR", "Евро").unwrap();

        delete_currency(&connection, "EUR").unwrap();

        assert!(!list_currencies(&connection)
            .unwrap()
            .iter()
            .any(|currency| currency.code == "EUR"));
    }

    #[test]
    fn delete_currency_rejects_primary_currency() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();

        assert!(matches!(
            delete_currency(&connection, "RUB"),
            Err(DbError::PrimaryCurrencyCannotDelete)
        ));
    }

    #[test]
    fn delete_currency_rejects_currency_used_by_income() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        add_currency(&connection, "EUR", "Евро").unwrap();
        connection
            .execute_batch(
                "INSERT INTO income_categories (name) VALUES ('Зарплата');
                 INSERT INTO incomes (date, category_id, amount, currency)
                    VALUES ('2026-01-01', 1, '12.50', 'EUR');",
            )
            .unwrap();

        assert!(matches!(
            delete_currency(&connection, "EUR"),
            Err(DbError::CurrencyInUse)
        ));
    }

    #[test]
    fn delete_currency_rejects_currency_used_by_expense() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        add_currency(&connection, "EUR", "Евро").unwrap();
        connection
            .execute_batch(
                "INSERT INTO expense_categories (name) VALUES ('Покупки');
                 INSERT INTO expenses (date, category_id, amount, currency)
                    VALUES ('2026-01-01', 1, '12.50', 'EUR');",
            )
            .unwrap();

        assert!(matches!(
            delete_currency(&connection, "EUR"),
            Err(DbError::CurrencyInUse)
        ));
    }

    #[test]
    fn delete_currency_rejects_currency_used_by_payment_document() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        add_currency(&connection, "EUR", "Евро").unwrap();
        connection
            .execute_batch(
                "INSERT INTO banks (name) VALUES ('Банк');
                 INSERT INTO payment_documents (bank_id, payment_system, card_type, amount, currency)
                    VALUES (1, 'VISA', 'debit', '0', 'EUR');",
            )
            .unwrap();

        assert!(matches!(
            delete_currency(&connection, "EUR"),
            Err(DbError::CurrencyInUse)
        ));
    }

    #[test]
    fn currency_schema_accepts_additional_codes_in_transactions_and_cards() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        add_currency(&connection, "EUR", "Евро").unwrap();
        connection
            .execute_batch(
                "INSERT INTO income_categories (name) VALUES ('Зарплата');
                 INSERT INTO expense_categories (name) VALUES ('Покупки');
                 INSERT INTO banks (name) VALUES ('Банк');
                 INSERT INTO incomes (date, category_id, amount, currency)
                    VALUES ('2026-01-01', 1, '12.50', 'EUR');
                 INSERT INTO expenses (date, category_id, amount, currency)
                    VALUES ('2026-01-02', 1, '3.25', 'EUR');
                 INSERT INTO payment_documents (bank_id, payment_system, card_type, amount, currency)
                    VALUES (1, 'VISA', 'debit', '0', 'EUR');",
            )
            .unwrap();

        let currency_rows = connection
            .query_row(
                "SELECT
                    (SELECT COUNT(*) FROM incomes WHERE currency = 'EUR'),
                    (SELECT COUNT(*) FROM expenses WHERE currency = 'EUR'),
                    (SELECT COUNT(*) FROM payment_documents WHERE currency = 'EUR')",
                [],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(currency_rows, (1, 1, 1));
    }

    #[test]
    fn currency_directory_rejects_multiple_primary_currencies() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();

        assert!(connection
            .execute(
                "UPDATE currencies SET is_primary = 1 WHERE code = 'USD'",
                []
            )
            .is_err());
    }

    #[test]
    fn set_currency_exchange_rate_stores_decimal_value_and_effective_date() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        add_currency(&connection, "EUR", "Евро").unwrap();
        let rate_date = NaiveDate::from_ymd_opt(2026, 2, 1).unwrap();

        set_currency_exchange_rate(
            &connection,
            "EUR",
            Decimal::from_str("1.0842").unwrap(),
            rate_date,
        )
        .unwrap();

        let euro = list_currencies(&connection)
            .unwrap()
            .into_iter()
            .find(|currency| currency.code == "EUR")
            .unwrap();
        assert_eq!(
            euro.rate_to_primary,
            Some(Decimal::from_str("1.0842").unwrap())
        );
        assert_eq!(euro.rate_date, Some(rate_date));
    }

    #[test]
    fn set_currency_exchange_rate_rejects_primary_and_over_precise_rates() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        add_currency(&connection, "EUR", "Евро").unwrap();
        let rate_date = NaiveDate::from_ymd_opt(2026, 2, 1).unwrap();

        assert!(matches!(
            set_currency_exchange_rate(&connection, "RUB", Decimal::ONE, rate_date),
            Err(DbError::PrimaryCurrencyRateImmutable)
        ));
        assert!(matches!(
            set_currency_exchange_rate(
                &connection,
                "EUR",
                Decimal::from_str("1.0000000000001").unwrap(),
                rate_date,
            ),
            Err(DbError::Domain(DomainError::ExchangeRatePrecision))
        ));
    }

    #[test]
    fn set_primary_currency_overflow_rolls_back_without_changing_rates() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        add_currency(&connection, "EUR", "Евро").unwrap();
        set_currency_exchange_rate(
            &connection,
            "EUR",
            Decimal::from_str("0.000000000001").unwrap(),
            NaiveDate::from_ymd_opt(2026, 2, 1).unwrap(),
        )
        .unwrap();
        set_currency_exchange_rate(
            &connection,
            "USD",
            Decimal::MAX,
            NaiveDate::from_ymd_opt(2026, 2, 1).unwrap(),
        )
        .unwrap();

        let result = set_primary_currency(&connection, "EUR");
        assert!(matches!(
            result,
            Err(DbError::Domain(DomainError::ExchangeRateOverflow))
        ));
        let primary = list_currencies(&connection)
            .unwrap()
            .into_iter()
            .find(|currency| currency.is_primary)
            .unwrap();
        assert_eq!(primary.code, "RUB");
    }

    #[test]
    fn set_primary_currency_rebases_known_rates_and_preserves_unknown_rates() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        add_currency(&connection, "EUR", "Евро").unwrap();
        add_currency(&connection, "GBP", "Фунт стерлингов").unwrap();
        set_currency_exchange_rate(
            &connection,
            "USD",
            Decimal::from(100),
            NaiveDate::from_ymd_opt(2026, 1, 3).unwrap(),
        )
        .unwrap();
        set_currency_exchange_rate(
            &connection,
            "EUR",
            Decimal::from(120),
            NaiveDate::from_ymd_opt(2026, 1, 5).unwrap(),
        )
        .unwrap();

        set_primary_currency(&connection, "EUR").unwrap();
        let currencies = list_currencies(&connection).unwrap();
        let currency_by_code =
            |code: &str| currencies.iter().find(|currency| currency.code == code);

        assert_eq!(
            currency_by_code("RUB").unwrap().rate_to_primary,
            Some(Decimal::from_str("0.008333333333333333333333").unwrap())
        );
        assert_eq!(
            currency_by_code("USD").unwrap().rate_to_primary,
            Some(Decimal::from_str("0.833333333333333333333333").unwrap())
        );
        assert_eq!(currency_by_code("GBP").unwrap().rate_to_primary, None);
        assert!(currency_by_code("EUR").unwrap().is_primary);
        assert_eq!(
            currency_by_code("USD").unwrap().rate_date,
            NaiveDate::from_ymd_opt(2026, 1, 3)
        );

        let change_to_unknown = set_primary_currency(&connection, "GBP");
        assert!(matches!(
            change_to_unknown,
            Err(DbError::PrimaryCurrencyRateUnavailable)
        ));
        assert!(list_currencies(&connection)
            .unwrap()
            .iter()
            .any(|currency| currency.code == "EUR" && currency.is_primary));
    }

    #[test]
    fn currency_migration_preserves_transactions_cards_and_rate_links() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("data.db");
        let legacy = create_legacy_database(&path, 7);
        legacy
            .execute_batch(
                "INSERT INTO payment_documents (
                    id, bank_id, payment_system, card_type, amount, currency,
                    affects_deposit_rate, min_monthly_spend
                 ) VALUES
                    (9, 1, 'VISA', 'debit', '200', 'USD', 0, NULL),
                    (10, 1, 'MIR', 'debit', '300', 'RUB', 1, '20');
                 INSERT INTO document_rate_links (id, document_id, savings_id)
                    VALUES (17, 10, 1);
                 UPDATE incomes SET payment_document_id = 9 WHERE id = 1;
                 UPDATE expenses
                    SET payment_document_id = 10, affects_deposit_rate = 1 WHERE id = 1;",
            )
            .unwrap();
        drop(legacy);

        let database = initialize(&path).unwrap();
        let linked_rows = database
            .query_row(
                "SELECT
                    (SELECT payment_document_id FROM incomes WHERE id = 1),
                    (SELECT payment_document_id FROM expenses WHERE id = 1),
                    (SELECT id FROM document_rate_links WHERE document_id = 10),
                    (SELECT currency FROM payment_documents WHERE id = 9)",
                [],
                |row| {
                    Ok((
                        row.get::<_, Option<i64>>(0)?,
                        row.get::<_, Option<i64>>(1)?,
                        row.get::<_, Option<i64>>(2)?,
                        row.get::<_, Option<String>>(3)?,
                    ))
                },
            )
            .unwrap();

        assert_eq!(
            linked_rows,
            (Some(9), Some(10), Some(17), Some("USD".to_owned()))
        );
        assert!(database
            .execute(
                "UPDATE payment_documents SET currency = 'EUR' WHERE id = 9",
                []
            )
            .is_err());
        let foreign_key_violations = database
            .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap();
        assert_eq!(foreign_key_violations, 0);
    }

    #[test]
    fn migration_adds_optional_card_currency_and_zero_debit_balance() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();

        let currency_column_exists = connection
            .query_row(
                "SELECT EXISTS (
                    SELECT 1 FROM pragma_table_info('payment_documents') WHERE name = 'currency'
                )",
                [],
                |row| row.get::<_, bool>(0),
            )
            .unwrap();
        let income_card_column_exists = connection
            .query_row(
                "SELECT EXISTS (
                    SELECT 1 FROM pragma_table_info('incomes') WHERE name = 'payment_document_id'
                )",
                [],
                |row| row.get::<_, bool>(0),
            )
            .unwrap();
        assert!(currency_column_exists);
        assert!(income_card_column_exists);

        save_bank(&connection, None, "Банк", "").unwrap();
        connection
            .execute(
                "INSERT INTO payment_documents (
                    bank_id, payment_system, card_type, amount, currency
                ) VALUES (1, 'VISA', 'debit', '0', 'RUB')",
                [],
            )
            .unwrap();
    }

    #[test]
    fn migration_v6_preserves_cards_and_rate_link_ids() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("data.db");
        let legacy = create_legacy_database(&path, 5);
        legacy.execute_batch("INSERT INTO payment_documents (id, bank_id, payment_system, card_type, amount, affects_deposit_rate, min_monthly_spend) VALUES (9, 1, 'MIR', 'debit', '10.25', 1, '20'); INSERT INTO document_rate_links (id, document_id, savings_id) VALUES (17, 9, 1);").unwrap();
        drop(legacy);
        let database = initialize(&path).unwrap();
        let card = database
            .query_row(
                "SELECT amount, currency FROM payment_documents WHERE id = 9",
                [],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
            )
            .unwrap();
        assert_eq!(card, ("10.25".to_owned(), None));
        let link = database
            .query_row(
                "SELECT id, document_id, savings_id FROM document_rate_links",
                [],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(link, (17, 9, 1));
        assert_eq!(
            database
                .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| {
                    row.get::<_, i64>(0)
                })
                .unwrap(),
            0
        );
        assert_eq!(migration_backup_count(directory.path()), 1);
    }

    #[test]
    fn income_card_credits_follow_edits_transfer_and_delete() {
        let dir = tempfile::tempdir().unwrap();
        let db = initialize(&dir.path().join("data.db")).unwrap();
        let bank = save_bank(&db, None, "Банк", "").unwrap();
        let category = save_category(
            &db,
            TransactionKind::Income,
            None,
            "Доход",
            None,
            true,
            None,
        )
        .unwrap();
        let mut details = payment_document_details(bank);
        details.amount = Decimal::ZERO;
        details.currency = Some(Currency::Rub);
        let first = save_payment_document(&db, None, &details).unwrap();
        details.amount = Decimal::from(5);
        let second = save_payment_document(&db, None, &details).unwrap();
        let date = NaiveDate::from_ymd_opt(2024, 1, 1).unwrap();
        let save = |id, amount, card| {
            super::save_transaction_with_card(
                &db,
                TransactionKind::Income,
                id,
                date,
                category,
                amount,
                Currency::Rub,
                "",
                card,
            )
        };
        let amount = Decimal::from_str("10.25").unwrap();
        let id = save(None, amount, Some(first)).unwrap();
        let balance = |card| {
            db.query_row(
                "SELECT amount FROM payment_documents WHERE id = ?1",
                [card],
                |row| row.get::<_, String>(0),
            )
            .unwrap()
        };
        assert_eq!(balance(first), "10.25");
        assert_eq!(
            list_transactions(&db, TransactionKind::Income, None, None, None, None, "").unwrap()[0]
                .payment_document_id,
            Some(first)
        );
        save(Some(id), Decimal::from(12), Some(first)).unwrap();
        assert_eq!(balance(first), "12");
        save(Some(id), Decimal::from(7), Some(second)).unwrap();
        assert_eq!(balance(first), "0");
        assert_eq!(balance(second), "12");
        super::delete_transaction(&db, TransactionKind::Income, id).unwrap();
        assert_eq!(balance(second), "5");
    }

    #[test]
    fn income_card_rejects_invalid_cards_and_rolls_back_errors() {
        let dir = tempfile::tempdir().unwrap();
        let db = initialize(&dir.path().join("data.db")).unwrap();
        let bank = save_bank(&db, None, "Банк", "").unwrap();
        let category = save_category(
            &db,
            TransactionKind::Income,
            None,
            "Доход",
            None,
            true,
            None,
        )
        .unwrap();
        let mut details = payment_document_details(bank);
        details.amount = Decimal::ZERO;
        details.currency = Some(Currency::Rub);
        let first = save_payment_document(&db, None, &details).unwrap();
        details.amount = Decimal::MAX;
        let full = save_payment_document(&db, None, &details).unwrap();
        details.card_type = PaymentCardType::Credit;
        details.due_date = NaiveDate::from_ymd_opt(2024, 2, 1);
        details.grace_period_days = Some(30);
        let credit = save_payment_document(&db, None, &details).unwrap();
        let mut no_currency_details = payment_document_details(bank);
        no_currency_details.amount = Decimal::ZERO;
        no_currency_details.currency = None;
        let no_currency = save_payment_document(&db, None, &no_currency_details).unwrap();
        let date = NaiveDate::from_ymd_opt(2024, 1, 1).unwrap();
        let save = |id, amount, currency, card| {
            super::save_transaction_with_card(
                &db,
                TransactionKind::Income,
                id,
                date,
                category,
                amount,
                currency,
                "",
                Some(card),
            )
        };
        assert!(matches!(
            save(None, Decimal::ONE, Currency::Rub, credit),
            Err(DbError::IncomeCardUnavailable)
        ));
        assert!(matches!(
            save(None, Decimal::ONE, Currency::Usd, first),
            Err(DbError::IncomeCardUnavailable)
        ));
        assert!(matches!(
            save(None, Decimal::ONE, Currency::Rub, full),
            Err(DbError::CardBalanceOverflow)
        ));
        assert!(matches!(
            save(None, Decimal::from_str("0.1").unwrap(), Currency::Rub, full),
            Err(DbError::CardBalanceOverflow)
        ));
        let id = save(None, Decimal::from(10), Currency::Rub, first).unwrap();
        assert!(matches!(
            save(Some(id), Decimal::from(20), Currency::Usd, first),
            Err(DbError::IncomeCardUnavailable)
        ));
        assert!(matches!(
            save(None, Decimal::ONE, Currency::Rub, no_currency),
            Err(DbError::IncomeCardUnavailable)
        ));
        assert!(db
            .execute(
                "INSERT INTO incomes (date, category_id, amount, currency, comment, payment_document_id)
                 VALUES ('2024-01-01', ?1, '1', 'USD', '', ?2)",
                rusqlite::params![category, first]
            )
            .is_err());
        assert!(db
            .execute("UPDATE incomes SET currency = 'USD' WHERE id = ?1", [id])
            .is_err());
        let unchanged =
            list_transactions(&db, TransactionKind::Income, None, None, None, None, "").unwrap();
        assert_eq!(unchanged.len(), 1);
        assert_eq!(unchanged[0].currency, Currency::Rub);
        assert_eq!(unchanged[0].amount, Decimal::from(10));
        assert!(matches!(
            save(Some(id), Decimal::ONE, Currency::Rub, full),
            Err(DbError::CardBalanceOverflow)
        ));
        let balance: String = db
            .query_row(
                "SELECT amount FROM payment_documents WHERE id = ?1",
                [first],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(balance, "10");
        assert!(matches!(
            delete_payment_document(&db, first),
            Err(DbError::IncomeCardInUse)
        ));
        db.execute(
            "UPDATE payment_documents SET amount = '0' WHERE id = ?1",
            [first],
        )
        .unwrap();
        assert!(matches!(
            super::delete_transaction(&db, TransactionKind::Income, id),
            Err(DbError::InsufficientCardBalance)
        ));
        let income =
            list_transactions(&db, TransactionKind::Income, None, None, None, None, "").unwrap();
        assert_eq!(income.len(), 1);
        assert_eq!(income[0].payment_document_id, Some(first));
        assert!(db
            .execute(
                "UPDATE payment_documents SET currency = 'USD' WHERE id = ?1",
                [first]
            )
            .is_err());
    }

    #[test]
    fn expenses_can_reference_cards_and_count_rate_with_debit_balance_updates() {
        let directory = tempfile::tempdir().unwrap();
        let database = initialize(&directory.path().join("data.db")).unwrap();
        let bank_id = save_bank(&database, None, "Банк", "").unwrap();
        let savings_id = save_savings(&database, None, &savings_details(bank_id)).unwrap();
        let category_id = save_category(
            &database,
            TransactionKind::Expense,
            None,
            "Покупки",
            None,
            true,
            Some(false),
        )
        .unwrap();

        let mut debit_details = payment_document_details(bank_id);
        debit_details.amount = Decimal::from(200);
        debit_details.currency = Some(Currency::Rub);
        debit_details.affects_deposit_rate = true;
        debit_details.min_monthly_spend = Some(Decimal::from(100));
        debit_details.savings_ids = vec![savings_id];
        let debit_card_id = save_payment_document(&database, None, &debit_details).unwrap();

        let mut credit_details = payment_document_details(bank_id);
        credit_details.card_type = PaymentCardType::Credit;
        credit_details.amount = Decimal::from(5000);
        credit_details.currency = Some(Currency::Rub);
        credit_details.due_date = NaiveDate::from_ymd_opt(2024, 2, 1);
        credit_details.grace_period_days = Some(30);
        credit_details.affects_deposit_rate = true;
        credit_details.min_monthly_spend = Some(Decimal::from(100));
        credit_details.savings_ids = vec![savings_id];
        let credit_card_id = save_payment_document(&database, None, &credit_details).unwrap();

        let mut unqualified_details = payment_document_details(bank_id);
        unqualified_details.amount = Decimal::from(1000);
        unqualified_details.currency = Some(Currency::Rub);
        let unqualified_card_id =
            save_payment_document(&database, None, &unqualified_details).unwrap();
        let mut usd_details = payment_document_details(bank_id);
        usd_details.amount = Decimal::ZERO;
        usd_details.currency = Some(Currency::Usd);
        let usd_card_id = save_payment_document(&database, None, &usd_details).unwrap();
        let mut no_currency_details = payment_document_details(bank_id);
        no_currency_details.amount = Decimal::ZERO;
        no_currency_details.currency = None;
        let no_currency_card_id =
            save_payment_document(&database, None, &no_currency_details).unwrap();

        let date = NaiveDate::from_ymd_opt(2024, 1, 15).unwrap();
        let save = |id, currency, card_id, affects_deposit_rate| {
            super::save_transaction_with_card_and_rate_effect(
                &database,
                TransactionKind::Expense,
                id,
                date,
                category_id,
                Decimal::from(42),
                currency,
                "магазин",
                card_id,
                affects_deposit_rate,
            )
        };

        assert!(matches!(
            save(None, Currency::Rub, None, true),
            Err(DbError::ExpenseCardUnavailable)
        ));
        assert!(matches!(
            save(None, Currency::Rub, Some(unqualified_card_id), true),
            Err(DbError::ExpenseCardUnavailable)
        ));
        assert!(matches!(
            save(None, Currency::Rub, Some(usd_card_id), false),
            Err(DbError::ExpenseCardUnavailable)
        ));
        assert!(matches!(
            save(None, Currency::Rub, Some(no_currency_card_id), false),
            Err(DbError::ExpenseCardUnavailable)
        ));

        let expense_id = save(None, Currency::Rub, Some(debit_card_id), true).unwrap();
        assert_eq!(
            list_payment_documents(&database, None, None, None)
                .unwrap()
                .iter()
                .find(|card| card.id == debit_card_id)
                .unwrap()
                .amount,
            Decimal::from(158)
        );
        assert!(matches!(
            save(Some(expense_id), Currency::Rub, Some(usd_card_id), false),
            Err(DbError::ExpenseCardUnavailable)
        ));
        let listed = list_transactions(
            &database,
            TransactionKind::Expense,
            None,
            None,
            None,
            None,
            "",
        )
        .unwrap();
        assert_eq!(listed[0].payment_document_id, Some(debit_card_id));
        assert!(listed[0].affects_deposit_rate);

        save_transaction(
            &database,
            TransactionKind::Expense,
            Some(expense_id),
            date,
            category_id,
            Decimal::from(24),
            Currency::Rub,
            "изменённый расход",
        )
        .unwrap();
        let preserved = list_transactions(
            &database,
            TransactionKind::Expense,
            None,
            None,
            None,
            None,
            "",
        )
        .unwrap();
        assert_eq!(preserved[0].payment_document_id, Some(debit_card_id));
        assert!(preserved[0].affects_deposit_rate);
        assert!(preserved[0].payment_document_balance_applied);
        assert_eq!(
            list_payment_documents(&database, None, None, None)
                .unwrap()
                .iter()
                .find(|card| card.id == debit_card_id)
                .unwrap()
                .amount,
            Decimal::from(176)
        );

        let mut debit_as_credit = debit_details.clone();
        debit_as_credit.card_type = PaymentCardType::Credit;
        debit_as_credit.due_date = NaiveDate::from_ymd_opt(2024, 2, 1);
        debit_as_credit.grace_period_days = Some(30);
        assert!(matches!(
            save_payment_document(&database, Some(debit_card_id), &debit_as_credit),
            Err(DbError::AppliedExpenseCardType)
        ));
        assert!(database
            .execute(
                "UPDATE payment_documents
                 SET card_type = 'credit', due_date = '2024-02-01', grace_period_days = 30
                 WHERE id = ?1",
                [debit_card_id]
            )
            .is_err());

        save(Some(expense_id), Currency::Rub, Some(credit_card_id), true).unwrap();
        let moved = list_transactions(
            &database,
            TransactionKind::Expense,
            None,
            None,
            None,
            None,
            "",
        )
        .unwrap();
        assert_eq!(moved[0].payment_document_id, Some(credit_card_id));
        assert!(moved[0].affects_deposit_rate);
        assert!(!moved[0].payment_document_balance_applied);
        assert_eq!(
            list_payment_documents(&database, None, None, None)
                .unwrap()
                .iter()
                .find(|card| card.id == debit_card_id)
                .unwrap()
                .amount,
            Decimal::from(200)
        );
        assert_eq!(
            list_payment_documents(&database, None, None, None)
                .unwrap()
                .iter()
                .find(|card| card.id == credit_card_id)
                .unwrap()
                .amount,
            Decimal::from(5000)
        );
        save(None, Currency::Rub, Some(credit_card_id), true).unwrap();
        let credit_expenses = list_transactions(
            &database,
            TransactionKind::Expense,
            None,
            None,
            None,
            None,
            "",
        )
        .unwrap();
        assert!(credit_expenses
            .iter()
            .filter(|expense| expense.payment_document_id == Some(credit_card_id))
            .all(|expense| !expense.payment_document_balance_applied));
        assert_eq!(
            list_payment_documents(&database, None, None, None)
                .unwrap()
                .iter()
                .find(|card| card.id == credit_card_id)
                .unwrap()
                .amount,
            Decimal::from(5000)
        );

        assert!(matches!(
            delete_payment_document(&database, credit_card_id),
            Err(DbError::ExpenseCardInUse)
        ));
        let mut disabled_rate = credit_details;
        disabled_rate.affects_deposit_rate = false;
        disabled_rate.min_monthly_spend = None;
        disabled_rate.savings_ids.clear();
        assert!(matches!(
            save_payment_document(&database, Some(credit_card_id), &disabled_rate),
            Err(DbError::ExpenseCardInUse)
        ));
        assert!(database
            .execute(
                "UPDATE payment_documents SET currency = 'USD' WHERE id = ?1",
                [credit_card_id]
            )
            .is_err());
        assert!(database
            .execute(
                "UPDATE payment_documents SET affects_deposit_rate = 0 WHERE id = ?1",
                [credit_card_id]
            )
            .is_err());
        assert!(database
            .execute(
                "UPDATE expenses SET payment_document_balance_applied = 1 WHERE id = ?1",
                [expense_id]
            )
            .is_err());
        assert!(database
            .execute(
                "INSERT INTO expenses (date, category_id, amount, currency, comment, payment_document_id, affects_deposit_rate)
                 VALUES ('2024-01-15', ?1, '1', 'USD', '', ?2, 0)",
                rusqlite::params![category_id, credit_card_id]
            )
            .is_err());
        assert!(database
            .execute(
                "UPDATE expenses SET currency = 'USD' WHERE id = ?1",
                [expense_id]
            )
            .is_err());
        assert!(database
            .execute(
                "INSERT INTO expenses (date, category_id, amount, currency, comment, affects_deposit_rate)
                 VALUES ('2024-01-15', ?1, '1', 'RUB', '', 1)",
                [category_id]
            )
            .is_err());
        assert!(database
            .execute(
                "INSERT INTO expenses (date, category_id, amount, currency, comment, payment_document_id, affects_deposit_rate)
                 VALUES ('2024-01-15', ?1, '1', 'RUB', '', ?2, 1)",
                rusqlite::params![category_id, unqualified_card_id]
            )
            .is_err());
    }

    #[test]
    fn expense_card_balance_changes_are_atomic_across_edit_move_unlink_and_delete() {
        let directory = tempfile::tempdir().unwrap();
        let database = initialize(&directory.path().join("data.db")).unwrap();
        let bank_id = save_bank(&database, None, "Банк", "").unwrap();
        let category_id = save_category(
            &database,
            TransactionKind::Expense,
            None,
            "Покупки",
            None,
            true,
            Some(false),
        )
        .unwrap();
        let mut first_details = payment_document_details(bank_id);
        first_details.amount = Decimal::from(100);
        first_details.currency = Some(Currency::Rub);
        let first_card = save_payment_document(&database, None, &first_details).unwrap();
        let mut second_details = first_details.clone();
        second_details.amount = Decimal::from(80);
        let second_card = save_payment_document(&database, None, &second_details).unwrap();
        let date = NaiveDate::from_ymd_opt(2026, 11, 20).unwrap();
        let save = |id, amount, card_id| {
            super::save_transaction_with_card_and_rate_effect(
                &database,
                TransactionKind::Expense,
                id,
                date,
                category_id,
                amount,
                Currency::Rub,
                "магазин",
                card_id,
                false,
            )
        };
        let balance = |card_id| {
            list_payment_documents(&database, None, None, None)
                .unwrap()
                .into_iter()
                .find(|card| card.id == card_id)
                .unwrap()
                .amount
        };

        let expense_id = save(None, Decimal::from(20), Some(first_card)).unwrap();
        assert_eq!(balance(first_card), Decimal::from(80));
        save(Some(expense_id), Decimal::from(25), Some(first_card)).unwrap();
        assert_eq!(balance(first_card), Decimal::from(75));
        save(Some(expense_id), Decimal::from(30), Some(second_card)).unwrap();
        assert_eq!(balance(first_card), Decimal::from(100));
        assert_eq!(balance(second_card), Decimal::from(50));
        save(Some(expense_id), Decimal::from(30), None).unwrap();
        assert_eq!(balance(second_card), Decimal::from(80));
        super::delete_transaction(&database, TransactionKind::Expense, expense_id).unwrap();
        assert_eq!(balance(second_card), Decimal::from(80));

        let deleted_expense = save(None, Decimal::from(10), Some(second_card)).unwrap();
        assert_eq!(balance(second_card), Decimal::from(70));
        super::delete_transaction(&database, TransactionKind::Expense, deleted_expense).unwrap();
        assert_eq!(balance(second_card), Decimal::from(80));

        database
            .execute(
                "UPDATE payment_documents SET amount = '5' WHERE id = ?1",
                [first_card],
            )
            .unwrap();
        assert!(matches!(
            save(None, Decimal::from(6), Some(first_card)),
            Err(DbError::InsufficientCardBalance)
        ));
        let expense_after_failed_create = save(None, Decimal::from(4), Some(first_card)).unwrap();
        assert_eq!(balance(first_card), Decimal::from(1));
        assert!(matches!(
            save(
                Some(expense_after_failed_create),
                Decimal::from(6),
                Some(first_card)
            ),
            Err(DbError::InsufficientCardBalance)
        ));
        assert_eq!(balance(first_card), Decimal::from(1));
        let saved_after_failed_edit = list_transactions(
            &database,
            TransactionKind::Expense,
            None,
            None,
            None,
            None,
            "",
        )
        .unwrap();
        assert_eq!(saved_after_failed_edit.len(), 1);
        assert_eq!(saved_after_failed_edit[0].amount, Decimal::from(4));
        assert!(saved_after_failed_edit[0].payment_document_balance_applied);
    }

    #[test]
    fn save_and_list_transaction_preserves_exact_decimal_value() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        let category_id = save_category(
            &connection,
            TransactionKind::Income,
            None,
            "Зарплата",
            None,
            true,
            None,
        )
        .unwrap();
        let amount = Decimal::from_str("12345678901234567890.1234").unwrap();
        save_transaction(
            &connection,
            TransactionKind::Income,
            None,
            NaiveDate::from_ymd_opt(2026, 11, 18).unwrap(),
            category_id,
            amount,
            Currency::Rub,
            "Оклад",
        )
        .unwrap();

        let transactions = list_transactions(
            &connection,
            TransactionKind::Income,
            Some(NaiveDate::from_ymd_opt(2026, 11, 18).unwrap()),
            None,
            Some(vec![category_id]),
            None,
            "оклад",
        )
        .unwrap();

        assert_eq!(transactions[0].amount, amount);
    }

    #[test]
    fn list_transactions_filters_income_by_bank_and_card() {
        let (_directory, connection, first_bank_id, first_card_id, second_card_id) =
            transaction_filter_fixture(TransactionKind::Income);

        let unfiltered = list_transactions_filtered(
            &connection,
            TransactionKind::Income,
            None,
            None,
            None,
            None,
            "",
            None,
            PaymentDocumentFilter::All,
        )
        .unwrap();
        assert_eq!(unfiltered.len(), 3);

        let bank_filtered = list_transactions_filtered(
            &connection,
            TransactionKind::Income,
            None,
            None,
            None,
            None,
            "",
            Some(first_bank_id),
            PaymentDocumentFilter::All,
        )
        .unwrap();
        assert_eq!(bank_filtered.len(), 1);
        assert_eq!(bank_filtered[0].payment_document_id, Some(first_card_id));

        let card_filtered = list_transactions_filtered(
            &connection,
            TransactionKind::Income,
            None,
            None,
            None,
            None,
            "",
            None,
            PaymentDocumentFilter::Card(second_card_id),
        )
        .unwrap();
        assert_eq!(card_filtered.len(), 1);
        assert_eq!(card_filtered[0].payment_document_id, Some(second_card_id));

        let without_card = list_transactions_filtered(
            &connection,
            TransactionKind::Income,
            None,
            None,
            None,
            None,
            "",
            None,
            PaymentDocumentFilter::WithoutCard,
        )
        .unwrap();
        assert_eq!(without_card.len(), 1);
        assert_eq!(without_card[0].comment, "Без карты");
        assert_eq!(without_card[0].payment_document_id, None);

        let bank_and_no_card = list_transactions_filtered(
            &connection,
            TransactionKind::Income,
            None,
            None,
            None,
            None,
            "",
            Some(first_bank_id),
            PaymentDocumentFilter::WithoutCard,
        )
        .unwrap();
        assert!(bank_and_no_card.is_empty());

        let mismatched_filters = list_transactions_filtered(
            &connection,
            TransactionKind::Income,
            None,
            None,
            None,
            None,
            "",
            Some(first_bank_id),
            PaymentDocumentFilter::Card(second_card_id),
        )
        .unwrap();
        assert!(mismatched_filters.is_empty());
    }

    #[test]
    fn list_transactions_filters_expenses_by_bank_and_card() {
        let (_directory, connection, first_bank_id, first_card_id, second_card_id) =
            transaction_filter_fixture(TransactionKind::Expense);

        let unfiltered = list_transactions_filtered(
            &connection,
            TransactionKind::Expense,
            None,
            None,
            None,
            None,
            "",
            None,
            PaymentDocumentFilter::All,
        )
        .unwrap();
        assert_eq!(unfiltered.len(), 3);

        let bank_filtered = list_transactions_filtered(
            &connection,
            TransactionKind::Expense,
            None,
            None,
            None,
            None,
            "",
            Some(first_bank_id),
            PaymentDocumentFilter::All,
        )
        .unwrap();
        assert_eq!(bank_filtered.len(), 1);
        assert_eq!(bank_filtered[0].payment_document_id, Some(first_card_id));

        let card_filtered = list_transactions_filtered(
            &connection,
            TransactionKind::Expense,
            None,
            None,
            None,
            None,
            "",
            None,
            PaymentDocumentFilter::Card(second_card_id),
        )
        .unwrap();
        assert_eq!(card_filtered.len(), 1);
        assert_eq!(card_filtered[0].payment_document_id, Some(second_card_id));

        let without_card = list_transactions_filtered(
            &connection,
            TransactionKind::Expense,
            None,
            None,
            None,
            None,
            "",
            None,
            PaymentDocumentFilter::WithoutCard,
        )
        .unwrap();
        assert_eq!(without_card.len(), 1);
        assert_eq!(without_card[0].comment, "Без карты");
        assert_eq!(without_card[0].payment_document_id, None);

        let mismatched_filters = list_transactions_filtered(
            &connection,
            TransactionKind::Expense,
            None,
            None,
            None,
            None,
            "",
            Some(first_bank_id),
            PaymentDocumentFilter::Card(second_card_id),
        )
        .unwrap();
        assert!(mismatched_filters.is_empty());
    }

    #[test]
    fn save_expense_with_place_persists_place_id_and_name() {
        let (_directory, connection, category_id, place_id) = expense_place_fixture();
        let date = NaiveDate::from_ymd_opt(2026, 11, 21).unwrap();

        let id = save_transaction_with_card_and_rate_effect_and_place(
            &connection,
            TransactionKind::Expense,
            None,
            date,
            category_id,
            Decimal::from(125),
            Currency::Rub,
            "Покупки",
            None,
            false,
            Some(place_id),
        )
        .unwrap();
        let transaction = list_transactions(
            &connection,
            TransactionKind::Expense,
            None,
            None,
            None,
            None,
            "",
        )
        .unwrap()
        .into_iter()
        .find(|transaction| transaction.id == id)
        .unwrap();

        assert_eq!(transaction.expense_place_id, Some(place_id));
        assert_eq!(
            transaction.expense_place_name.as_deref(),
            Some("Магазин у дома")
        );
    }

    #[test]
    fn expense_place_updates_preserve_debit_card_balance_adjustments() {
        let (_directory, connection, category_id, place_id) = expense_place_fixture();
        let bank_id = save_bank(&connection, None, "Банк", "").unwrap();
        let mut card_details = payment_document_details(bank_id);
        card_details.currency = Some(Currency::Rub);
        card_details.amount = Decimal::from(100);
        let card_id = save_payment_document(&connection, None, &card_details).unwrap();
        let date = NaiveDate::from_ymd_opt(2026, 11, 21).unwrap();

        let id = save_transaction_with_card_and_rate_effect_and_place(
            &connection,
            TransactionKind::Expense,
            None,
            date,
            category_id,
            Decimal::from(25),
            Currency::Rub,
            "Оплата картой",
            Some(card_id),
            false,
            Some(place_id),
        )
        .unwrap();
        let card_after_create = list_payment_documents(&connection, None, None, None)
            .unwrap()
            .into_iter()
            .find(|card| card.id == card_id)
            .unwrap();
        assert_eq!(card_after_create.amount, Decimal::from(75));

        save_transaction_with_card_and_rate_effect_and_place(
            &connection,
            TransactionKind::Expense,
            Some(id),
            date,
            category_id,
            Decimal::from(40),
            Currency::Rub,
            "Исправленная оплата",
            Some(card_id),
            false,
            None,
        )
        .unwrap();
        let card_after_update = list_payment_documents(&connection, None, None, None)
            .unwrap()
            .into_iter()
            .find(|card| card.id == card_id)
            .unwrap();

        assert_eq!(card_after_update.amount, Decimal::from(60));

        assert!(matches!(
            save_transaction_with_card_and_rate_effect_and_place(
                &connection,
                TransactionKind::Expense,
                Some(id),
                date,
                category_id,
                Decimal::from(55),
                Currency::Rub,
                "Ошибка",
                Some(card_id),
                false,
                Some(place_id + 1000),
            ),
            Err(DbError::ExpensePlaceUnavailable)
        ));
        let unchanged_card = list_payment_documents(&connection, None, None, None)
            .unwrap()
            .into_iter()
            .find(|card| card.id == card_id)
            .unwrap();
        let unchanged_expense = list_transactions(
            &connection,
            TransactionKind::Expense,
            None,
            None,
            None,
            None,
            "",
        )
        .unwrap()
        .into_iter()
        .find(|expense| expense.id == id)
        .unwrap();
        assert_eq!(unchanged_card.amount, Decimal::from(60));
        assert_eq!(unchanged_expense.amount, Decimal::from(40));
        assert_eq!(unchanged_expense.expense_place_id, None);
    }

    #[test]
    fn old_transaction_api_preserves_place_and_extended_api_can_clear_it() {
        let (_directory, connection, category_id, place_id) = expense_place_fixture();
        let date = NaiveDate::from_ymd_opt(2026, 11, 21).unwrap();
        let id = save_transaction_with_card_and_rate_effect_and_place(
            &connection,
            TransactionKind::Expense,
            None,
            date,
            category_id,
            Decimal::from(125),
            Currency::Rub,
            "Покупки",
            None,
            false,
            Some(place_id),
        )
        .unwrap();

        save_transaction(
            &connection,
            TransactionKind::Expense,
            Some(id),
            date,
            category_id,
            Decimal::from(150),
            Currency::Rub,
            "Исправлено",
        )
        .unwrap();
        let after_legacy_update = list_transactions(
            &connection,
            TransactionKind::Expense,
            None,
            None,
            None,
            None,
            "",
        )
        .unwrap()
        .into_iter()
        .find(|transaction| transaction.id == id)
        .unwrap();
        assert_eq!(after_legacy_update.expense_place_id, Some(place_id));

        let other_place_id = save_expense_place(&connection, None, "Кафе", None).unwrap();
        save_transaction_with_card_and_rate_effect_and_place(
            &connection,
            TransactionKind::Expense,
            Some(id),
            date,
            category_id,
            Decimal::from(150),
            Currency::Rub,
            "Исправлено",
            None,
            false,
            Some(other_place_id),
        )
        .unwrap();
        let after_change = list_transactions(
            &connection,
            TransactionKind::Expense,
            None,
            None,
            None,
            None,
            "",
        )
        .unwrap()
        .into_iter()
        .find(|transaction| transaction.id == id)
        .unwrap();
        assert_eq!(after_change.expense_place_id, Some(other_place_id));
        assert_eq!(after_change.expense_place_name.as_deref(), Some("Кафе"));

        save_transaction_with_card_and_rate_effect_and_place(
            &connection,
            TransactionKind::Expense,
            Some(id),
            date,
            category_id,
            Decimal::from(150),
            Currency::Rub,
            "Исправлено",
            None,
            false,
            None,
        )
        .unwrap();
        let after_clear = list_transactions(
            &connection,
            TransactionKind::Expense,
            None,
            None,
            None,
            None,
            "",
        )
        .unwrap()
        .into_iter()
        .find(|transaction| transaction.id == id)
        .unwrap();
        assert_eq!(after_clear.expense_place_id, None);
    }

    #[test]
    fn list_transactions_can_filter_expenses_by_place() {
        let (_directory, connection, category_id, first_place_id) = expense_place_fixture();
        let second_place_id = save_expense_place(&connection, None, "Кафе", None).unwrap();
        let date = NaiveDate::from_ymd_opt(2026, 11, 21).unwrap();
        let first_id = save_transaction_with_card_and_rate_effect_and_place(
            &connection,
            TransactionKind::Expense,
            None,
            date,
            category_id,
            Decimal::ONE,
            Currency::Rub,
            "Первая",
            None,
            false,
            Some(first_place_id),
        )
        .unwrap();
        save_transaction_with_card_and_rate_effect_and_place(
            &connection,
            TransactionKind::Expense,
            None,
            date,
            category_id,
            Decimal::ONE,
            Currency::Rub,
            "Вторая",
            None,
            false,
            Some(second_place_id),
        )
        .unwrap();
        save_transaction(
            &connection,
            TransactionKind::Expense,
            None,
            date,
            category_id,
            Decimal::ONE,
            Currency::Rub,
            "Без места",
        )
        .unwrap();

        let filtered = list_transactions_filtered_by_place(
            &connection,
            TransactionKind::Expense,
            None,
            None,
            None,
            None,
            "",
            None,
            PaymentDocumentFilter::All,
            Some(first_place_id),
        )
        .unwrap();

        assert_eq!(
            filtered
                .iter()
                .map(|transaction| transaction.id)
                .collect::<Vec<_>>(),
            [first_id]
        );
    }

    #[test]
    fn delete_category_is_rejected_when_transactions_reference_it() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        let category_id = save_category(
            &connection,
            TransactionKind::Expense,
            None,
            "Продукты",
            None,
            true,
            Some(false),
        )
        .unwrap();
        save_transaction(
            &connection,
            TransactionKind::Expense,
            None,
            NaiveDate::from_ymd_opt(2026, 11, 18).unwrap(),
            category_id,
            Decimal::ONE,
            Currency::Rub,
            "",
        )
        .unwrap();

        let error =
            delete_category(&connection, TransactionKind::Expense, category_id).unwrap_err();

        assert!(matches!(error, DbError::EntityInUse));

        let transaction_count = connection
            .query_row(
                "SELECT COUNT(*) FROM expenses WHERE category_id = ?1",
                [category_id],
                |row| row.get::<_, i64>(0),
            )
            .unwrap();
        assert_eq!(transaction_count, 1);
    }

    #[test]
    fn delete_category_removes_unused_income_category() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        let category_id = save_category(
            &connection,
            TransactionKind::Income,
            None,
            "Зарплата",
            None,
            true,
            None,
        )
        .unwrap();

        delete_category(&connection, TransactionKind::Income, category_id).unwrap();

        let category_count = connection
            .query_row(
                "SELECT COUNT(*) FROM income_categories WHERE id = ?1",
                [category_id],
                |row| row.get::<_, i64>(0),
            )
            .unwrap();
        assert_eq!(category_count, 0);
    }

    #[test]
    fn delete_category_removes_unused_expense_category() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        let category_id = save_category(
            &connection,
            TransactionKind::Expense,
            None,
            "Продукты",
            None,
            true,
            Some(false),
        )
        .unwrap();

        delete_category(&connection, TransactionKind::Expense, category_id).unwrap();

        let category_count = connection
            .query_row(
                "SELECT COUNT(*) FROM expense_categories WHERE id = ?1",
                [category_id],
                |row| row.get::<_, i64>(0),
            )
            .unwrap();
        assert_eq!(category_count, 0);
    }

    #[test]
    fn delete_category_is_rejected_when_child_categories_exist() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        let parent_id = save_category(
            &connection,
            TransactionKind::Income,
            None,
            "Основное",
            None,
            true,
            None,
        )
        .unwrap();
        let child_id = save_category(
            &connection,
            TransactionKind::Income,
            None,
            "Зарплата",
            Some(parent_id),
            true,
            None,
        )
        .unwrap();

        let error = delete_category(&connection, TransactionKind::Income, parent_id).unwrap_err();

        assert!(matches!(error, DbError::EntityInUse));
        let category_count = connection
            .query_row(
                "SELECT COUNT(*) FROM income_categories WHERE id IN (?1, ?2)",
                [parent_id, child_id],
                |row| row.get::<_, i64>(0),
            )
            .unwrap();
        assert_eq!(category_count, 2);
    }

    #[test]
    fn save_transaction_rejects_non_positive_amount() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        let category_id = save_category(
            &connection,
            TransactionKind::Income,
            None,
            "Подарок",
            None,
            true,
            None,
        )
        .unwrap();

        let result = save_transaction(
            &connection,
            TransactionKind::Income,
            None,
            NaiveDate::from_ymd_opt(2026, 11, 18).unwrap(),
            category_id,
            Decimal::ZERO,
            Currency::Rub,
            "",
        );

        assert!(matches!(result, Err(DbError::InvalidAmount)));
    }

    #[test]
    fn list_transaction_amounts_uses_inclusive_dates_without_category_or_search_filters() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        let income_category = save_category(
            &connection,
            TransactionKind::Income,
            None,
            "Зарплата",
            None,
            true,
            None,
        )
        .unwrap();
        let other_income_category = save_category(
            &connection,
            TransactionKind::Income,
            None,
            "Подарок",
            None,
            true,
            None,
        )
        .unwrap();
        let expense_category = save_category(
            &connection,
            TransactionKind::Expense,
            None,
            "Дом",
            None,
            true,
            Some(false),
        )
        .unwrap();
        save_transaction(
            &connection,
            TransactionKind::Income,
            None,
            NaiveDate::from_ymd_opt(2024, 1, 1).unwrap(),
            income_category,
            Decimal::from(10),
            Currency::Rub,
            "первый день",
        )
        .unwrap();
        save_transaction(
            &connection,
            TransactionKind::Income,
            None,
            NaiveDate::from_ymd_opt(2024, 1, 31).unwrap(),
            other_income_category,
            Decimal::from(20),
            Currency::Usd,
            "последний день",
        )
        .unwrap();
        save_transaction(
            &connection,
            TransactionKind::Expense,
            None,
            NaiveDate::from_ymd_opt(2024, 1, 31).unwrap(),
            expense_category,
            Decimal::from(4),
            Currency::Rub,
            "не подходит поиску",
        )
        .unwrap();
        save_transaction(
            &connection,
            TransactionKind::Expense,
            None,
            NaiveDate::from_ymd_opt(2024, 2, 1).unwrap(),
            expense_category,
            Decimal::from(6),
            Currency::Usd,
            "после периода",
        )
        .unwrap();

        let in_period = list_transaction_amounts(
            &connection,
            NaiveDate::from_ymd_opt(2024, 1, 1),
            NaiveDate::from_ymd_opt(2024, 1, 31),
        )
        .unwrap();
        let all_time = list_transaction_amounts(&connection, None, None).unwrap();
        let from_only =
            list_transaction_amounts(&connection, NaiveDate::from_ymd_opt(2024, 1, 31), None)
                .unwrap();
        let to_only =
            list_transaction_amounts(&connection, None, NaiveDate::from_ymd_opt(2024, 1, 1))
                .unwrap();

        assert_eq!(in_period.len(), 3);
        assert_eq!(all_time.len(), 4);
        assert_eq!(from_only.len(), 3);
        assert_eq!(to_only.len(), 1);
    }

    #[test]
    fn list_transaction_comments_combines_unique_non_empty_comments_and_reflects_updates() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        let income_category = save_category(
            &connection,
            TransactionKind::Income,
            None,
            "Зарплата",
            None,
            true,
            None,
        )
        .unwrap();
        let expense_category = save_category(
            &connection,
            TransactionKind::Expense,
            None,
            "Дом",
            None,
            true,
            Some(false),
        )
        .unwrap();
        let date = NaiveDate::from_ymd_opt(2026, 11, 20).unwrap();
        let income_id = save_transaction(
            &connection,
            TransactionKind::Income,
            None,
            date,
            income_category,
            Decimal::from(10),
            Currency::Rub,
            "Зарплата",
        )
        .unwrap();
        for (kind, category_id, comment) in [
            (TransactionKind::Expense, expense_category, "Зарплата"),
            (
                TransactionKind::Expense,
                expense_category,
                "Коммунальные услуги",
            ),
            (TransactionKind::Income, income_category, ""),
            (TransactionKind::Expense, expense_category, "   "),
        ] {
            save_transaction(
                &connection,
                kind,
                None,
                date,
                category_id,
                Decimal::from(1),
                Currency::Rub,
                comment,
            )
            .unwrap();
        }

        let initial_comments = list_transaction_comments(&connection).unwrap();
        assert_eq!(initial_comments.len(), 2);
        assert!(initial_comments.contains(&"Зарплата".to_owned()));
        assert!(initial_comments.contains(&"Коммунальные услуги".to_owned()));

        save_transaction(
            &connection,
            TransactionKind::Income,
            Some(income_id),
            date,
            income_category,
            Decimal::from(10),
            Currency::Rub,
            "Новая зарплата",
        )
        .unwrap();

        let updated_comments = list_transaction_comments(&connection).unwrap();
        assert_eq!(updated_comments.len(), 3);
        assert!(updated_comments.contains(&"Зарплата".to_owned()));
        assert!(updated_comments.contains(&"Новая зарплата".to_owned()));
    }

    #[test]
    fn list_transaction_amounts_includes_transactions_added_after_previous_read() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        let category_id = save_category(
            &connection,
            TransactionKind::Income,
            None,
            "Зарплата",
            None,
            true,
            None,
        )
        .unwrap();

        let before_save = list_transaction_amounts(&connection, None, None).unwrap();
        save_transaction(
            &connection,
            TransactionKind::Income,
            None,
            NaiveDate::from_ymd_opt(2024, 1, 1).unwrap(),
            category_id,
            Decimal::from(15),
            Currency::Rub,
            "новая операция",
        )
        .unwrap();
        let after_save = list_transaction_amounts(&connection, None, None).unwrap();

        assert!(before_save.is_empty());
        assert_eq!(after_save.len(), 1);
    }

    #[test]
    fn list_transaction_amounts_reports_malformed_decimal_values() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        connection
            .execute_batch("PRAGMA ignore_check_constraints = ON;")
            .unwrap();
        connection
            .execute(
                "INSERT INTO income_categories (name) VALUES ('Зарплата')",
                [],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO incomes (date, category_id, amount, currency, comment)
                 VALUES ('2024-01-01', 1, 'повреждено', 'RUB', '')",
                [],
            )
            .unwrap();

        let error = list_transaction_amounts(&connection, None, None).unwrap_err();

        assert!(matches!(error, DbError::Sqlite(_)));
    }

    #[test]
    fn category_update_rejects_hierarchy_cycles() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        let parent_id = save_category(
            &connection,
            TransactionKind::Expense,
            None,
            "Дом",
            None,
            true,
            Some(false),
        )
        .unwrap();
        let child_id = save_category(
            &connection,
            TransactionKind::Expense,
            None,
            "Счета",
            Some(parent_id),
            true,
            Some(false),
        )
        .unwrap();

        let result = save_category(
            &connection,
            TransactionKind::Expense,
            Some(parent_id),
            "Дом",
            Some(child_id),
            true,
            Some(false),
        );

        assert!(matches!(result, Err(DbError::CategoryCycle)));
    }

    #[test]
    fn migration_from_previous_schema_creates_a_sqlite_backup() {
        let directory = tempfile::tempdir().unwrap();
        let database_path = directory.path().join("data.db");
        let previous_database = rusqlite::Connection::open(&database_path).unwrap();
        previous_database
            .execute_batch(include_str!("../migrations/V1__initial.sql"))
            .unwrap();
        previous_database
            .execute_batch(
                "CREATE TABLE schema_migrations (
                    version INTEGER PRIMARY KEY NOT NULL,
                    applied_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
                );
                INSERT INTO schema_migrations (version) VALUES (1);
                INSERT INTO app_settings (key, value) VALUES ('theme', 'dark');",
            )
            .unwrap();
        drop(previous_database);

        let connection = initialize(&database_path).unwrap();
        let preserved_setting = connection
            .query_row(
                "SELECT value FROM app_settings WHERE key = 'theme'",
                [],
                |row| row.get::<_, String>(0),
            )
            .unwrap();
        let backup_count = std::fs::read_dir(directory.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .contains("before-migration-v17")
            })
            .count();

        assert_eq!(preserved_setting, "dark");
        assert_eq!(backup_count, 1);
    }

    #[test]
    fn save_and_list_savings_preserves_decimal_precision_and_supports_filters() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        let bank_id = save_bank(&connection, None, "Банк", "").unwrap();
        let other_bank_id = save_bank(&connection, None, "Другой банк", "").unwrap();
        let savings_id = save_savings(&connection, None, &savings_details(bank_id)).unwrap();

        let details = list_savings(&connection, Some(bank_id), Some(true), "семейный").unwrap();
        let account = &details[0];
        assert_eq!(details.len(), 1);
        assert_eq!(account.id, savings_id);
        assert_eq!(
            account.amount,
            Decimal::from_str("12345678901234567890.1234").unwrap()
        );
        assert_eq!(account.base_rate, Decimal::from_str("5.25").unwrap());
        assert_eq!(account.currency, None);
        assert_eq!(
            account.rate_after_threshold,
            Some(Decimal::from_str("7.5").unwrap())
        );
        assert_eq!(
            account.threshold_amount,
            Some(Decimal::from_str("50000.75").unwrap())
        );
        assert_eq!(account.term_type, SavingsTerm::Limited);
        assert_eq!(account.opened_date, savings_details(bank_id).opened_date);
        assert_eq!(
            account.interest_accrual_date,
            savings_details(bank_id).interest_accrual_date
        );

        let other_bank = savings_details(other_bank_id);
        save_savings(&connection, None, &other_bank).unwrap();
        assert_eq!(
            list_savings(&connection, Some(other_bank_id), Some(true), "")
                .unwrap()
                .len(),
            1
        );
        assert!(list_savings(&connection, None, Some(false), "")
            .unwrap()
            .is_empty());
    }

    #[test]
    fn save_and_list_savings_preserves_other_interest_destination() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        let bank_id = save_bank(&connection, None, "Банк", "").unwrap();
        let mut details = savings_details(bank_id);
        details.interest_destination = InterestDestination::Other;

        let savings_id = save_savings(&connection, None, &details).unwrap();
        let savings = list_savings(&connection, Some(bank_id), Some(true), "")
            .unwrap()
            .into_iter()
            .find(|account| account.id == savings_id)
            .unwrap();

        assert_eq!(savings.interest_destination, InterestDestination::Other);
    }

    #[test]
    fn savings_currency_is_saved_and_filterable_without_changing_unknown_records() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        let bank_id = save_bank(&connection, None, "Банк", "").unwrap();

        let mut rub = savings_details(bank_id);
        rub.currency = Some(Currency::Rub);
        save_savings(&connection, None, &rub).unwrap();
        let mut usd = savings_details(bank_id);
        usd.title = "Долларовый резерв".to_owned();
        usd.currency = Some(Currency::Usd);
        save_savings(&connection, None, &usd).unwrap();
        let unknown_id = save_savings(&connection, None, &savings_details(bank_id)).unwrap();

        assert_eq!(
            list_savings_filtered(
                &connection,
                Some(bank_id),
                Some(true),
                Some(Currency::Rub),
                "семейный",
            )
            .unwrap()
            .iter()
            .map(|account| account.currency)
            .collect::<Vec<_>>(),
            [Some(Currency::Rub)]
        );
        assert_eq!(
            list_savings_filtered(
                &connection,
                Some(bank_id),
                Some(true),
                Some(Currency::Usd),
                "долларовый",
            )
            .unwrap()
            .iter()
            .map(|account| account.currency)
            .collect::<Vec<_>>(),
            [Some(Currency::Usd)]
        );
        let all_savings = list_savings(&connection, None, None, "").unwrap();
        assert_eq!(all_savings.len(), 3);
        assert_eq!(
            all_savings
                .iter()
                .find(|account| account.id == unknown_id)
                .unwrap()
                .currency,
            None
        );
    }

    #[test]
    fn save_savings_rejects_incomplete_threshold_and_unknown_bank() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        let bank_id = save_bank(&connection, None, "Банк", "").unwrap();
        let mut incomplete = savings_details(bank_id);
        incomplete.threshold_amount = None;

        let threshold_error = save_savings(&connection, None, &incomplete).unwrap_err();
        assert!(matches!(
            threshold_error,
            DbError::Domain(DomainError::IncompleteSavingsThreshold)
        ));

        let missing_bank_error = save_savings(&connection, None, &savings_details(-1)).unwrap_err();
        assert!(matches!(
            missing_bank_error,
            DbError::SavingsBankUnavailable
        ));
    }

    #[test]
    fn savings_account_update_and_delete_preserve_bank_restrictions() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        let bank_id = save_bank(&connection, None, "Банк", "").unwrap();
        let savings_id = save_savings(&connection, None, &savings_details(bank_id)).unwrap();
        let mut updated = savings_details(bank_id);
        updated.title = "Резерв на отпуск".to_owned();
        updated.rate_after_threshold = None;
        updated.threshold_amount = None;
        updated.term_type = SavingsTerm::Unlimited;
        updated.term_end_date = None;
        updated.opened_date = None;
        updated.interest_accrual_date = NaiveDate::from_ymd_opt(2026, 2, 1);
        updated.interest_destination = InterestDestination::Withdraw;
        updated.is_active = false;

        save_savings(&connection, Some(savings_id), &updated).unwrap();
        assert!(matches!(
            delete_bank(&connection, bank_id),
            Err(DbError::EntityInUse)
        ));
        let account = list_savings(&connection, Some(bank_id), Some(false), "отпуск")
            .unwrap()
            .remove(0);
        assert_eq!(account.title, "Резерв на отпуск");
        assert_eq!(account.term_type, SavingsTerm::Unlimited);
        assert_eq!(account.opened_date, None);
        assert_eq!(
            account.interest_accrual_date,
            NaiveDate::from_ymd_opt(2026, 2, 1)
        );
        assert_eq!(account.interest_destination, InterestDestination::Withdraw);
        delete_savings(&connection, savings_id).unwrap();
        assert!(list_savings(&connection, None, None, "")
            .unwrap()
            .is_empty());
        delete_bank(&connection, bank_id).unwrap();
    }

    #[test]
    fn list_savings_reports_corrupted_decimal_instead_of_defaulting() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        let bank_id = save_bank(&connection, None, "Банк", "").unwrap();
        save_savings(&connection, None, &savings_details(bank_id)).unwrap();
        connection
            .execute_batch("PRAGMA ignore_check_constraints = ON;")
            .unwrap();
        connection
            .execute("UPDATE savings SET amount = 'не число'", [])
            .unwrap();

        assert!(matches!(
            list_savings(&connection, None, None, ""),
            Err(DbError::Sqlite(rusqlite::Error::FromSqlConversionFailure(
                ..
            )))
        ));
    }

    #[test]
    fn list_savings_reports_corrupted_date_instead_of_defaulting() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        let bank_id = save_bank(&connection, None, "Банк", "").unwrap();
        save_savings(&connection, None, &savings_details(bank_id)).unwrap();
        let constraint_error = connection
            .execute("UPDATE savings SET opened_date = '2024-02-31'", [])
            .unwrap_err();
        assert!(matches!(
            constraint_error,
            rusqlite::Error::SqliteFailure(ref error, _)
                if error.code == rusqlite::ErrorCode::ConstraintViolation
        ));
        connection
            .execute_batch("PRAGMA ignore_check_constraints = ON;")
            .unwrap();
        connection
            .execute("UPDATE savings SET opened_date = '2024-02-31'", [])
            .unwrap();

        assert!(matches!(
            list_savings(&connection, None, None, ""),
            Err(DbError::Sqlite(rusqlite::Error::FromSqlConversionFailure(
                ..
            )))
        ));
    }

    #[test]
    fn migration_from_v4_adds_optional_savings_dates_and_creates_backup() {
        let directory = tempfile::tempdir().unwrap();
        let database_path = directory.path().join("data.db");
        drop(create_legacy_database(&database_path, 4));

        let connection = initialize(&database_path).unwrap();
        let savings_dates = connection
            .query_row(
                "SELECT opened_date, interest_accrual_date FROM savings WHERE id = 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                    ))
                },
            )
            .unwrap();
        let migration_version = connection
            .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap();
        drop(connection);

        let backup_path = std::fs::read_dir(directory.path())
            .unwrap()
            .filter_map(Result::ok)
            .find(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("data.before-migration-v17-")
            })
            .expect("upgrade from V4 should create a backup")
            .path();
        let backup = Connection::open(backup_path).unwrap();
        let backup_version = backup
            .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap();

        assert_eq!(savings_dates, (None, None));
        assert_eq!(migration_version, MIGRATIONS.last().unwrap().version);
        assert_eq!(backup_version, 4);
    }

    #[test]
    fn list_savings_reports_unknown_persisted_enum_values() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        let bank_id = save_bank(&connection, None, "Банк", "").unwrap();
        save_savings(&connection, None, &savings_details(bank_id)).unwrap();
        connection
            .execute_batch("PRAGMA ignore_check_constraints = ON;")
            .unwrap();
        connection
            .execute("UPDATE savings SET term_type = 'future'", [])
            .unwrap();

        assert!(matches!(
            list_savings(&connection, None, None, ""),
            Err(DbError::Sqlite(rusqlite::Error::FromSqlConversionFailure(
                ..
            )))
        ));
    }

    #[test]
    fn payment_document_crud_preserves_decimal_and_filters() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        let bank_id = save_bank(&connection, None, "Банк", "").unwrap();
        let savings_id = save_savings(&connection, None, &savings_details(bank_id)).unwrap();
        let mut details = payment_document_details(bank_id);
        details.name = Some("Основная карта".to_owned());
        details.affects_deposit_rate = true;
        details.min_monthly_spend = Some(Decimal::from_str("10000.25").unwrap());
        details.savings_ids = vec![savings_id];

        let id = save_payment_document(&connection, None, &details).unwrap();
        let listed = list_payment_documents(
            &connection,
            Some(bank_id),
            Some(PaymentCardType::Debit),
            Some(PaymentSystem::MasterCard),
        )
        .unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, id);
        assert_eq!(listed[0].name.as_deref(), Some("Основная карта"));
        assert_eq!(listed[0].amount, details.amount);
        assert_eq!(listed[0].min_monthly_spend, details.min_monthly_spend);
        assert_eq!(listed[0].linked_savings[0].id, savings_id);

        let mut updated = details;
        updated.payment_system = PaymentSystem::Mir;
        updated.card_type = PaymentCardType::Credit;
        updated.name = Some("Кредитная карта".to_owned());
        updated.amount = Decimal::from_str("5000.01").unwrap();
        updated.due_date = NaiveDate::from_ymd_opt(2026, 12, 1);
        updated.grace_period_days = Some(55);
        save_payment_document(&connection, Some(id), &updated).unwrap();

        let filtered = list_payment_documents(
            &connection,
            Some(bank_id),
            Some(PaymentCardType::Credit),
            Some(PaymentSystem::Mir),
        )
        .unwrap();
        assert_eq!(filtered[0].amount, updated.amount);
        assert_eq!(filtered[0].name.as_deref(), Some("Кредитная карта"));
        assert_eq!(filtered[0].due_date, updated.due_date);
        assert_eq!(filtered[0].grace_period_days, Some(55));

        updated.name = None;
        save_payment_document(&connection, Some(id), &updated).unwrap();
        assert_eq!(
            list_payment_documents(&connection, None, None, None).unwrap()[0].name,
            None
        );
        assert!(
            list_payment_documents(&connection, None, Some(PaymentCardType::Debit), None)
                .unwrap()
                .is_empty()
        );

        delete_payment_document(&connection, id).unwrap();
        let link_count = connection
            .query_row(
                "SELECT COUNT(*) FROM document_rate_links WHERE document_id = ?1",
                [id],
                |row| row.get::<_, i64>(0),
            )
            .unwrap();
        assert_eq!(link_count, 0);
        assert_eq!(
            list_savings(&connection, Some(bank_id), None, "")
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn payment_document_currency_filter_returns_only_matching_known_currency() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        let bank_id = save_bank(&connection, None, "Банк", "").unwrap();

        let mut rub = payment_document_details(bank_id);
        rub.currency = Some(Currency::Rub);
        save_payment_document(&connection, None, &rub).unwrap();
        let mut usd = payment_document_details(bank_id);
        usd.payment_system = PaymentSystem::Mir;
        usd.currency = Some(Currency::Usd);
        save_payment_document(&connection, None, &usd).unwrap();
        save_payment_document(&connection, None, &payment_document_details(bank_id)).unwrap();

        let filtered = list_payment_documents_filtered(
            &connection,
            None,
            Some(PaymentCardType::Debit),
            Some(PaymentSystem::Mir),
            Some(Currency::Usd),
        )
        .unwrap();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].currency, Some(Currency::Usd));
        assert_eq!(
            list_payment_documents(&connection, None, None, None)
                .unwrap()
                .len(),
            3
        );
    }

    #[test]
    fn payment_document_update_rolls_back_when_link_insert_fails() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        let first_bank = save_bank(&connection, None, "Первый банк", "").unwrap();
        let second_bank = save_bank(&connection, None, "Второй банк", "").unwrap();
        let first_savings = save_savings(&connection, None, &savings_details(first_bank)).unwrap();
        let second_savings =
            save_savings(&connection, None, &savings_details(second_bank)).unwrap();
        let mut details = payment_document_details(first_bank);
        details.affects_deposit_rate = true;
        details.min_monthly_spend = Some(Decimal::from(1000));
        details.savings_ids = vec![first_savings];
        let id = save_payment_document(&connection, None, &details).unwrap();

        connection
            .execute_batch(
                "CREATE TRIGGER force_test_link_failure
                 BEFORE INSERT ON document_rate_links
                 BEGIN SELECT RAISE(ABORT, 'test failure'); END;",
            )
            .unwrap();
        let mut updated = details;
        updated.bank_id = second_bank;
        updated.savings_ids = vec![second_savings];
        assert!(save_payment_document(&connection, Some(id), &updated).is_err());
        connection
            .execute_batch("DROP TRIGGER force_test_link_failure;")
            .unwrap();

        let persisted = list_payment_documents(&connection, Some(first_bank), None, None).unwrap();
        assert_eq!(persisted.len(), 1);
        assert_eq!(persisted[0].bank_id, first_bank);
        assert_eq!(persisted[0].linked_savings[0].id, first_savings);
    }

    #[test]
    fn payment_document_triggers_reject_direct_cross_bank_changes() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        let first_bank = save_bank(&connection, None, "Первый банк", "").unwrap();
        let second_bank = save_bank(&connection, None, "Второй банк", "").unwrap();
        let first_savings = save_savings(&connection, None, &savings_details(first_bank)).unwrap();
        let second_savings =
            save_savings(&connection, None, &savings_details(second_bank)).unwrap();
        let mut details = payment_document_details(first_bank);
        details.affects_deposit_rate = true;
        details.min_monthly_spend = Some(Decimal::from(1000));
        details.savings_ids = vec![first_savings];
        let document_id = save_payment_document(&connection, None, &details).unwrap();

        assert!(connection
            .execute(
                "INSERT INTO document_rate_links (document_id, savings_id) VALUES (?1, ?2)",
                rusqlite::params![document_id, second_savings],
            )
            .is_err());
        assert!(connection
            .execute(
                "UPDATE document_rate_links SET savings_id = ?1 WHERE document_id = ?2",
                rusqlite::params![second_savings, document_id],
            )
            .is_err());
        assert!(connection
            .execute(
                "UPDATE payment_documents SET bank_id = ?1 WHERE id = ?2",
                rusqlite::params![second_bank, document_id],
            )
            .is_err());
        assert!(connection
            .execute(
                "UPDATE savings SET bank_id = ?1 WHERE id = ?2",
                rusqlite::params![second_bank, first_savings],
            )
            .is_err());
        assert!(connection
            .execute(
                "UPDATE payment_documents
                 SET affects_deposit_rate = 0, min_monthly_spend = NULL WHERE id = ?1",
                [document_id],
            )
            .is_err());
    }

    #[test]
    fn list_payment_documents_reports_corrupted_decimal() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        let bank_id = save_bank(&connection, None, "Банк", "").unwrap();
        save_payment_document(&connection, None, &payment_document_details(bank_id)).unwrap();
        connection
            .execute_batch("PRAGMA ignore_check_constraints = ON;")
            .unwrap();
        connection
            .execute("UPDATE payment_documents SET amount = 'не число'", [])
            .unwrap();
        assert!(matches!(
            list_payment_documents(&connection, None, None, None),
            Err(DbError::Sqlite(rusqlite::Error::FromSqlConversionFailure(
                ..
            )))
        ));
    }

    #[test]
    fn list_payment_documents_reports_unknown_payment_system() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        let bank_id = save_bank(&connection, None, "Банк", "").unwrap();
        save_payment_document(&connection, None, &payment_document_details(bank_id)).unwrap();
        connection
            .execute_batch("PRAGMA ignore_check_constraints = ON;")
            .unwrap();
        connection
            .execute("UPDATE payment_documents SET payment_system = 'future'", [])
            .unwrap();

        assert!(matches!(
            list_payment_documents(&connection, None, None, None),
            Err(DbError::Sqlite(rusqlite::Error::FromSqlConversionFailure(
                ..
            )))
        ));
    }

    #[test]
    fn load_analysis_transactions_filters_inclusive_dates_and_kind() {
        let directory = tempfile::tempdir().unwrap();
        let database_path = directory.path().join("data.db");
        let connection = initialize(&database_path).unwrap();
        let income_category = save_category(
            &connection,
            TransactionKind::Income,
            None,
            "Зарплата",
            None,
            true,
            None,
        )
        .unwrap();
        let expense_category = save_category(
            &connection,
            TransactionKind::Expense,
            None,
            "Покупки",
            None,
            true,
            Some(false),
        )
        .unwrap();
        for (kind, category_id, day, amount, currency) in [
            (
                TransactionKind::Income,
                income_category,
                NaiveDate::from_ymd_opt(2026, 12, 31).unwrap(),
                Decimal::from(99),
                Currency::Rub,
            ),
            (
                TransactionKind::Income,
                income_category,
                NaiveDate::from_ymd_opt(2027, 1, 1).unwrap(),
                Decimal::from(10),
                Currency::Rub,
            ),
            (
                TransactionKind::Income,
                income_category,
                NaiveDate::from_ymd_opt(2027, 1, 31).unwrap(),
                Decimal::from(20),
                Currency::Usd,
            ),
            (
                TransactionKind::Expense,
                expense_category,
                NaiveDate::from_ymd_opt(2027, 1, 15).unwrap(),
                Decimal::from(30),
                Currency::Rub,
            ),
            (
                TransactionKind::Expense,
                expense_category,
                NaiveDate::from_ymd_opt(2027, 2, 1).unwrap(),
                Decimal::from(40),
                Currency::Rub,
            ),
        ] {
            save_transaction(
                &connection,
                kind,
                None,
                day,
                category_id,
                amount,
                currency,
                "",
            )
            .unwrap();
        }

        let all_kinds = load_analysis_transactions(
            &database_path,
            NaiveDate::from_ymd_opt(2027, 1, 1),
            NaiveDate::from_ymd_opt(2027, 1, 31),
            None,
        )
        .unwrap();
        let income_only = load_analysis_transactions(
            &database_path,
            NaiveDate::from_ymd_opt(2027, 1, 1),
            NaiveDate::from_ymd_opt(2027, 1, 31),
            Some(TransactionKind::Income),
        )
        .unwrap();

        assert_eq!(all_kinds.len(), 3);
        assert_eq!(income_only.len(), 2);
        assert!(all_kinds
            .iter()
            .any(|entry| entry.amount == Decimal::from(10)));
        assert!(all_kinds
            .iter()
            .any(|entry| entry.amount == Decimal::from(20)));
    }

    #[test]
    fn load_analysis_transactions_by_category_filters_income_and_expenses_independently() {
        let directory = tempfile::tempdir().unwrap();
        let database_path = directory.path().join("data.db");
        let connection = initialize(&database_path).unwrap();
        let shared_category_id: i64 = connection
            .query_row(
                "SELECT COALESCE(MAX(id), 0) + 1 FROM (
                    SELECT id FROM income_categories
                    UNION ALL
                    SELECT id FROM expense_categories
                )",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let income_category_one = shared_category_id;
        let income_category_two = shared_category_id + 1;
        let expense_category_one = income_category_one;
        let expense_category_two = income_category_two;
        connection
            .execute(
                "INSERT INTO income_categories (id, name, parent_id, is_active)
                 VALUES (?1, ?2, NULL, 1)",
                params![income_category_one, "Доход 1"],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO income_categories (id, name, parent_id, is_active)
                 VALUES (?1, ?2, NULL, 1)",
                params![income_category_two, "Доход 2"],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO expense_categories (id, name, parent_id, is_active, is_regular)
                 VALUES (?1, ?2, NULL, 1, 0)",
                params![expense_category_one, "Расход 1"],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO expense_categories (id, name, parent_id, is_active, is_regular)
                 VALUES (?1, ?2, NULL, 1, 0)",
                params![expense_category_two, "Расход 2"],
            )
            .unwrap();

        for (kind, category_id, amount) in [
            (TransactionKind::Income, income_category_one, 10),
            (TransactionKind::Income, income_category_two, 20),
            (TransactionKind::Expense, expense_category_one, 30),
            (TransactionKind::Expense, expense_category_two, 40),
        ] {
            save_transaction(
                &connection,
                kind,
                None,
                NaiveDate::from_ymd_opt(2027, 1, 15).unwrap(),
                category_id,
                Decimal::from(amount),
                Currency::Rub,
                "",
            )
            .unwrap();
        }

        let income_filter_only = load_analysis_transactions_by_category(
            &database_path,
            None,
            None,
            Some(income_category_two),
            None,
        )
        .unwrap();
        assert_eq!(
            income_filter_only
                .iter()
                .map(|entry| (entry.kind, entry.category_id))
                .collect::<Vec<_>>(),
            vec![
                (TransactionKind::Income, income_category_two),
                (TransactionKind::Expense, expense_category_one),
                (TransactionKind::Expense, expense_category_two),
            ]
        );

        let both_filters = load_analysis_transactions_by_category(
            &database_path,
            None,
            None,
            Some(income_category_two),
            Some(expense_category_one),
        )
        .unwrap();
        assert_eq!(
            both_filters
                .iter()
                .map(|entry| (entry.kind, entry.category_id))
                .collect::<Vec<_>>(),
            vec![
                (TransactionKind::Income, income_category_two),
                (TransactionKind::Expense, expense_category_one),
            ]
        );
        assert_eq!(income_category_one, expense_category_one);
        assert_eq!(income_category_two, expense_category_two);
    }

    #[test]
    fn load_analysis_transactions_by_category_includes_recursive_descendants() {
        let directory = tempfile::tempdir().unwrap();
        let database_path = directory.path().join("data.db");
        let connection = initialize(&database_path).unwrap();

        let income_root = save_category(
            &connection,
            TransactionKind::Income,
            None,
            "Зарплата",
            None,
            true,
            None,
        )
        .unwrap();
        let income_child = save_category(
            &connection,
            TransactionKind::Income,
            None,
            "Премии",
            Some(income_root),
            true,
            None,
        )
        .unwrap();
        let income_grandchild = save_category(
            &connection,
            TransactionKind::Income,
            None,
            "Годовая премия",
            Some(income_child),
            true,
            None,
        )
        .unwrap();
        let other_income_root = save_category(
            &connection,
            TransactionKind::Income,
            None,
            "Пособия",
            None,
            true,
            None,
        )
        .unwrap();
        let other_income_child = save_category(
            &connection,
            TransactionKind::Income,
            None,
            "Пособие по уходу",
            Some(other_income_root),
            true,
            None,
        )
        .unwrap();

        let expense_root = save_category(
            &connection,
            TransactionKind::Expense,
            None,
            "Жильё",
            None,
            true,
            Some(false),
        )
        .unwrap();
        let expense_child = save_category(
            &connection,
            TransactionKind::Expense,
            None,
            "Коммунальные услуги",
            Some(expense_root),
            true,
            Some(false),
        )
        .unwrap();
        let other_expense_root = save_category(
            &connection,
            TransactionKind::Expense,
            None,
            "Транспорт",
            None,
            true,
            Some(false),
        )
        .unwrap();
        let other_expense_child = save_category(
            &connection,
            TransactionKind::Expense,
            None,
            "Такси",
            Some(other_expense_root),
            true,
            Some(false),
        )
        .unwrap();

        for (kind, category_id, month, day, amount) in [
            (TransactionKind::Income, income_root, 1, 1, 10),
            (TransactionKind::Income, income_child, 1, 15, 20),
            (TransactionKind::Income, income_grandchild, 1, 31, 30),
            (TransactionKind::Income, other_income_child, 1, 10, 900),
            (TransactionKind::Income, income_grandchild, 2, 1, 700),
            (TransactionKind::Expense, expense_root, 1, 1, 40),
            (TransactionKind::Expense, expense_child, 1, 31, 50),
            (TransactionKind::Expense, other_expense_child, 1, 10, 800),
            (TransactionKind::Expense, expense_child, 2, 1, 600),
        ] {
            save_transaction(
                &connection,
                kind,
                None,
                NaiveDate::from_ymd_opt(2027, month, day).unwrap(),
                category_id,
                Decimal::from(amount),
                Currency::Rub,
                "",
            )
            .unwrap();
        }
        connection
            .execute(
                "UPDATE income_categories SET is_active = 0 WHERE id = ?1",
                [income_grandchild],
            )
            .unwrap();
        connection
            .execute(
                "UPDATE expense_categories SET is_active = 0 WHERE id = ?1",
                [expense_child],
            )
            .unwrap();
        drop(connection);

        let transactions = load_analysis_transactions_by_category(
            &database_path,
            NaiveDate::from_ymd_opt(2027, 1, 1),
            NaiveDate::from_ymd_opt(2027, 1, 31),
            Some(income_root),
            Some(expense_root),
        )
        .unwrap();

        assert_eq!(
            transactions
                .iter()
                .map(|entry| (entry.kind, entry.category_id))
                .collect::<Vec<_>>(),
            vec![
                (TransactionKind::Income, income_root),
                (TransactionKind::Income, income_child),
                (TransactionKind::Income, income_grandchild),
                (TransactionKind::Expense, expense_root),
                (TransactionKind::Expense, expense_child),
            ]
        );

        let summary = summarize_analysis(&transactions).unwrap();
        assert_eq!(
            summary
                .totals
                .iter()
                .map(|total| (total.kind, total.amount))
                .collect::<Vec<_>>(),
            vec![
                (TransactionKind::Income, Decimal::from(60)),
                (TransactionKind::Expense, Decimal::from(90)),
            ]
        );
    }

    #[test]
    fn load_analysis_transactions_does_not_create_missing_database() {
        let directory = tempfile::tempdir().unwrap();
        let database_path = directory.path().join("missing.db");

        assert!(load_analysis_transactions(&database_path, None, None, None).is_err());
        assert!(!database_path.exists());
    }

    #[test]
    fn load_analysis_transactions_reports_corrupted_decimal() {
        let directory = tempfile::tempdir().unwrap();
        let database_path = directory.path().join("data.db");
        let connection = initialize(&database_path).unwrap();
        let category_id = save_category(
            &connection,
            TransactionKind::Income,
            None,
            "Зарплата",
            None,
            true,
            None,
        )
        .unwrap();
        save_transaction(
            &connection,
            TransactionKind::Income,
            None,
            NaiveDate::from_ymd_opt(2027, 1, 1).unwrap(),
            category_id,
            Decimal::ONE,
            Currency::Rub,
            "",
        )
        .unwrap();
        connection
            .execute_batch("PRAGMA ignore_check_constraints = ON;")
            .unwrap();
        connection
            .execute("UPDATE incomes SET amount = 'не число'", [])
            .unwrap();

        assert!(matches!(
            load_analysis_transactions(&database_path, None, None, None),
            Err(DbError::Sqlite(rusqlite::Error::FromSqlConversionFailure(
                ..
            )))
        ));
    }

    #[test]
    fn app_settings_can_be_read_and_updated() {
        let directory = tempfile::tempdir().unwrap();
        let database = initialize(&directory.path().join("data.db")).unwrap();

        assert_eq!(get_app_setting(&database, "theme").unwrap(), None);
        set_app_setting(&database, "theme", "dark").unwrap();

        assert_eq!(
            get_app_setting(&database, "theme").unwrap(),
            Some("dark".to_owned())
        );
    }

    #[test]
    fn start_fullscreen_setting_can_be_read_and_updated() {
        let directory = tempfile::tempdir().unwrap();
        let database = initialize(&directory.path().join("data.db")).unwrap();

        assert_eq!(
            get_app_setting(&database, "start_fullscreen").unwrap(),
            None
        );

        set_app_setting(&database, "start_fullscreen", "true").unwrap();
        assert_eq!(
            get_app_setting(&database, "start_fullscreen").unwrap(),
            Some("true".to_owned())
        );

        set_app_setting(&database, "start_fullscreen", "false").unwrap();
        assert_eq!(
            get_app_setting(&database, "start_fullscreen").unwrap(),
            Some("false".to_owned())
        );
    }

    #[test]
    fn export_database_backup_includes_committed_wal_changes() {
        let directory = tempfile::tempdir().unwrap();
        let database_path = directory.path().join("data.db");
        let backup_path = directory.path().join("export.db");
        let database = initialize(&database_path).unwrap();
        let journal_mode = database
            .query_row("PRAGMA journal_mode = WAL", [], |row| {
                row.get::<_, String>(0)
            })
            .unwrap();
        assert_eq!(journal_mode.to_ascii_lowercase(), "wal");
        set_app_setting(&database, "theme", "light").unwrap();

        export_database_backup_from_path(&database_path, &backup_path).unwrap();

        let exported =
            Connection::open_with_flags(&backup_path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        assert_eq!(
            get_app_setting(&exported, "theme").unwrap(),
            Some("light".to_owned())
        );
    }

    #[test]
    fn export_database_backup_does_not_replace_an_existing_file() {
        let directory = tempfile::tempdir().unwrap();
        let database_path = directory.path().join("data.db");
        let backup_path = directory.path().join("export.db");
        drop(initialize(&database_path).unwrap());
        std::fs::write(&backup_path, b"keep existing file").unwrap();

        let error = export_database_backup_from_path(&database_path, &backup_path).unwrap_err();

        assert!(matches!(error, DbError::BackupDestinationExists));
        assert_eq!(std::fs::read(backup_path).unwrap(), b"keep existing file");
    }

    #[test]
    fn staged_import_preserves_current_database_and_keeps_a_backup() {
        let directory = tempfile::tempdir().unwrap();
        let database_path = directory.path().join("data.db");
        let source_path = directory.path().join("source.db");

        let current = initialize(&database_path).unwrap();
        set_app_setting(&current, "theme", "light").unwrap();
        drop(current);
        let source = initialize(&source_path).unwrap();
        set_app_setting(&source, "theme", "dark").unwrap();
        drop(source);

        stage_database_import(&source_path, &database_path).unwrap();
        assert!(has_pending_database_import(&database_path));
        let current = Connection::open(&database_path).unwrap();
        assert_eq!(
            get_app_setting(&current, "theme").unwrap(),
            Some("light".to_owned())
        );
        drop(current);

        assert!(restore_pending_database_import(&database_path).unwrap());
        let imported = initialize(&database_path).unwrap();
        assert_eq!(
            get_app_setting(&imported, "theme").unwrap(),
            Some("dark".to_owned())
        );
        let backup_path = std::fs::read_dir(directory.path())
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .find(|path| {
                path.file_name()
                    .is_some_and(|name| name.to_string_lossy().contains("before-import"))
            })
            .expect("the replaced database should have a backup");
        let backup =
            Connection::open_with_flags(&backup_path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        assert_eq!(
            get_app_setting(&backup, "theme").unwrap(),
            Some("light".to_owned())
        );
    }

    #[test]
    fn invalid_import_does_not_change_the_current_database() {
        let directory = tempfile::tempdir().unwrap();
        let database_path = directory.path().join("data.db");
        let source_path = directory.path().join("invalid.db");
        let database = initialize(&database_path).unwrap();
        set_app_setting(&database, "theme", "system").unwrap();
        std::fs::write(&source_path, b"not a SQLite database").unwrap();

        assert!(stage_database_import(&source_path, &database_path).is_err());
        assert!(!has_pending_database_import(&database_path));
        assert_eq!(
            get_app_setting(&database, "theme").unwrap(),
            Some("system".to_owned())
        );
    }

    #[test]
    fn importing_a_supported_older_schema_upgrades_the_staged_copy() {
        let directory = tempfile::tempdir().unwrap();
        let database_path = directory.path().join("data.db");
        let source_path = directory.path().join("older.db");
        drop(create_legacy_database(&source_path, 7));

        stage_database_import(&source_path, &database_path).unwrap();
        assert!(restore_pending_database_import(&database_path).unwrap());

        let imported = initialize(&database_path).unwrap();
        let imported_version = imported
            .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap();
        assert_eq!(imported_version, MIGRATIONS.last().unwrap().version);
    }

    #[test]
    fn transfer_between_accounts_preserves_total_with_exact_decimal_values() {
        let (_directory, connection, first_card, second_card, savings_id) = transfer_fixture();
        let total_before = Decimal::from_str("1000.5").unwrap()
            + Decimal::from_str("100.25").unwrap()
            + Decimal::from_str("500.75").unwrap();

        let first = transfer_details(
            TransferOperationType::Transfer,
            TransferEndpoint::Card(first_card),
            TransferEndpoint::Savings(savings_id),
            "12.34567890123456789012",
        );
        save_transfer(&connection, None, &first).unwrap();
        let second = transfer_details(
            TransferOperationType::Transfer,
            TransferEndpoint::Savings(savings_id),
            TransferEndpoint::Card(second_card),
            "0.00000000000000000001",
        );
        save_transfer(&connection, None, &second).unwrap();

        let total_after = Decimal::from_str(&card_balance(&connection, first_card)).unwrap()
            + Decimal::from_str(&card_balance(&connection, second_card)).unwrap()
            + Decimal::from_str(&savings_balance(&connection, savings_id)).unwrap();
        assert_eq!(total_after, total_before);
        assert_eq!(
            savings_balance(&connection, savings_id),
            "513.09567890123456789011"
        );
        assert_eq!(
            card_balance(&connection, second_card),
            "100.25000000000000000001"
        );
    }

    #[test]
    fn insufficient_funds_rejects_transfer_without_changing_any_balance() {
        let (_directory, connection, first_card, second_card, savings_id) = transfer_fixture();
        let details = transfer_details(
            TransferOperationType::Transfer,
            TransferEndpoint::Card(first_card),
            TransferEndpoint::Card(second_card),
            "2000",
        );

        assert!(matches!(
            save_transfer(&connection, None, &details),
            Err(DbError::InsufficientFunds)
        ));
        assert_eq!(card_balance(&connection, first_card), "1000.5");
        assert_eq!(card_balance(&connection, second_card), "100.25");
        assert_eq!(savings_balance(&connection, savings_id), "500.75");

        let savings_details = transfer_details(
            TransferOperationType::Withdrawal,
            TransferEndpoint::Savings(savings_id),
            TransferEndpoint::Cash,
            "500.76",
        );
        assert!(matches!(
            save_transfer(&connection, None, &savings_details),
            Err(DbError::InsufficientFunds)
        ));
        assert_eq!(savings_balance(&connection, savings_id), "500.75");
    }

    #[test]
    fn editing_transfer_reverses_old_legs_and_applies_new_ones_exactly() {
        let (_directory, connection, first_card, second_card, _) = transfer_fixture();
        let original = transfer_details(
            TransferOperationType::Transfer,
            TransferEndpoint::Card(first_card),
            TransferEndpoint::Card(second_card),
            "100.1234567890123456789",
        );
        let id = save_transfer(&connection, None, &original).unwrap();

        let mut updated = original.clone();
        updated.amount = Decimal::from_str("250.99999999999999999999").unwrap();
        save_transfer(&connection, Some(id), &updated).unwrap();

        assert_eq!(
            card_balance(&connection, first_card),
            "749.50000000000000000001"
        );
        assert_eq!(
            card_balance(&connection, second_card),
            "351.24999999999999999999"
        );
        let records =
            list_transfers_filtered(&connection, None, None, None, None, None, None, "").unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].amount, updated.amount);
    }

    #[allow(clippy::too_many_arguments)]
    fn insert_transfer_sql(
        connection: &Connection,
        operation_type: &str,
        source_kind: &str,
        source_card: Option<i64>,
        source_savings: Option<i64>,
        destination_kind: &str,
        destination_card: Option<i64>,
        destination_savings: Option<i64>,
        currency: &str,
    ) -> Result<(), rusqlite::Error> {
        connection
            .execute(
                "INSERT INTO transfers (
                    operation_date, operation_type, source_kind, source_payment_document_id,
                    source_savings_id, destination_kind, destination_payment_document_id,
                    destination_savings_id, amount, currency, comment, created_at
                 ) VALUES ('2026-11-21', ?1, ?2, ?3, ?4, ?5, ?6, ?7, '1', ?8, NULL, 'now')",
                params![
                    operation_type,
                    source_kind,
                    source_card,
                    source_savings,
                    destination_kind,
                    destination_card,
                    destination_savings,
                    currency
                ],
            )
            .map(|_| ())
    }

    #[test]
    fn direct_sql_transfer_insert_is_protected_by_database_constraints() {
        let (_directory, connection, first_card, second_card, savings_id) = transfer_fixture();
        let bank_id: i64 = connection
            .query_row(
                "SELECT bank_id FROM payment_documents WHERE id = ?1",
                [first_card],
                |row| row.get(0),
            )
            .unwrap();
        let mut credit_card = payment_document_details(bank_id);
        credit_card.card_type = PaymentCardType::Credit;
        credit_card.amount = Decimal::ONE;
        credit_card.currency = Some(Currency::Rub);
        credit_card.due_date = NaiveDate::from_ymd_opt(2026, 12, 1);
        credit_card.grace_period_days = Some(0);
        let credit_card_id = save_payment_document(&connection, None, &credit_card).unwrap();

        assert!(insert_transfer_sql(
            &connection,
            "transfer",
            "card",
            Some(credit_card_id),
            None,
            "card",
            Some(second_card),
            None,
            "RUB"
        )
        .is_err());
        assert!(insert_transfer_sql(
            &connection,
            "transfer",
            "card",
            Some(first_card),
            None,
            "card",
            Some(second_card),
            None,
            "USD"
        )
        .is_err());
        assert!(insert_transfer_sql(
            &connection,
            "transfer",
            "card",
            Some(first_card),
            None,
            "card",
            Some(first_card),
            None,
            "RUB"
        )
        .is_err());
        assert!(insert_transfer_sql(
            &connection,
            "transfer",
            "card",
            Some(first_card),
            None,
            "savings",
            None,
            Some(savings_id),
            "RUB"
        )
        .is_ok());
    }

    #[test]
    fn transfer_history_protects_accounts_from_deletion_and_unsafe_changes() {
        let (_directory, connection, first_card, second_card, savings_id) = transfer_fixture();
        let details = transfer_details(
            TransferOperationType::Transfer,
            TransferEndpoint::Card(first_card),
            TransferEndpoint::Savings(savings_id),
            "10",
        );
        save_transfer(&connection, None, &details).unwrap();

        assert!(delete_payment_document(&connection, first_card).is_err());
        assert!(delete_savings(&connection, savings_id).is_err());
        assert!(connection
            .execute(
                "UPDATE payment_documents SET card_type = 'credit' WHERE id = ?1",
                [first_card]
            )
            .is_err());
        assert!(connection
            .execute(
                "UPDATE payment_documents SET currency = 'USD' WHERE id = ?1",
                [first_card]
            )
            .is_err());
        assert!(connection
            .execute(
                "UPDATE savings SET currency = 'USD' WHERE id = ?1",
                [savings_id]
            )
            .is_err());
        assert_eq!(card_balance(&connection, second_card), "100.25");
    }

    #[test]
    fn list_transfers_filtered_combines_all_conditions_with_inclusive_dates() {
        let (_directory, connection, first_card, _, savings_id) = transfer_fixture();
        let bank_id: i64 = connection
            .query_row(
                "SELECT bank_id FROM payment_documents WHERE id = ?1",
                [first_card],
                |row| row.get(0),
            )
            .unwrap();
        let mut dollar_card = payment_document_details(bank_id);
        dollar_card.name = Some("Валютная карта".to_owned());
        dollar_card.amount = Decimal::from_str("100").unwrap();
        dollar_card.currency = Some(Currency::Usd);
        let dollar_card_id = save_payment_document(&connection, None, &dollar_card).unwrap();

        let mut top_up = transfer_details(
            TransferOperationType::TopUp,
            TransferEndpoint::External,
            TransferEndpoint::Card(first_card),
            "10",
        );
        top_up.operation_date = NaiveDate::from_ymd_opt(2026, 11, 20).unwrap();
        top_up.comment = Some("Пополнение карты".to_owned());
        save_transfer(&connection, None, &top_up).unwrap();

        let mut transfer = transfer_details(
            TransferOperationType::Transfer,
            TransferEndpoint::Card(first_card),
            TransferEndpoint::Savings(savings_id),
            "5",
        );
        transfer.operation_date = NaiveDate::from_ymd_opt(2026, 11, 21).unwrap();
        transfer.comment = Some("Перевод на вклад".to_owned());
        let transfer_id = save_transfer(&connection, None, &transfer).unwrap();

        let mut dollar_top_up = transfer_details(
            TransferOperationType::TopUp,
            TransferEndpoint::External,
            TransferEndpoint::Card(dollar_card_id),
            "7",
        );
        dollar_top_up.operation_date = NaiveDate::from_ymd_opt(2026, 11, 22).unwrap();
        dollar_top_up.currency = Currency::Usd;
        dollar_top_up.comment = Some("Доллары".to_owned());
        save_transfer(&connection, None, &dollar_top_up).unwrap();

        let all =
            list_transfers_filtered(&connection, None, None, None, None, None, None, "").unwrap();
        assert_eq!(all.len(), 3);
        let one_day = list_transfers_filtered(
            &connection,
            NaiveDate::from_ymd_opt(2026, 11, 21),
            NaiveDate::from_ymd_opt(2026, 11, 21),
            None,
            None,
            None,
            None,
            "",
        )
        .unwrap();
        assert_eq!(one_day[0].operation_type, TransferOperationType::Transfer);
        let by_type = list_transfers_filtered(
            &connection,
            None,
            None,
            Some(TransferOperationType::Transfer),
            None,
            None,
            None,
            "",
        )
        .unwrap();
        assert_eq!(by_type.len(), 1);
        let by_source = list_transfers_filtered(
            &connection,
            None,
            None,
            None,
            Some(TransferEndpoint::External),
            None,
            None,
            "",
        )
        .unwrap();
        assert_eq!(by_source.len(), 2);
        let by_destination = list_transfers_filtered(
            &connection,
            None,
            None,
            None,
            None,
            Some(TransferEndpoint::Savings(savings_id)),
            None,
            "",
        )
        .unwrap();
        assert_eq!(by_destination.len(), 1);
        let by_currency = list_transfers_filtered(
            &connection,
            None,
            None,
            None,
            None,
            None,
            Some(Currency::Usd),
            "",
        )
        .unwrap();
        assert_eq!(by_currency.len(), 1);
        assert_eq!(by_currency[0].amount, Decimal::from_str("7").unwrap());
        let by_search =
            list_transfers_filtered(&connection, None, None, None, None, None, None, "ВКЛАД")
                .unwrap();
        assert_eq!(by_search.len(), 1);
        assert_eq!(by_search[0].id, transfer_id);
    }

    #[test]
    fn inactive_savings_remain_in_history_but_are_rejected_for_new_transfers() {
        let (_directory, connection, first_card, _, savings_id) = transfer_fixture();
        let details = transfer_details(
            TransferOperationType::Transfer,
            TransferEndpoint::Card(first_card),
            TransferEndpoint::Savings(savings_id),
            "10",
        );
        save_transfer(&connection, None, &details).unwrap();

        let account = list_savings(&connection, None, None, "")
            .unwrap()
            .into_iter()
            .find(|account| account.id == savings_id)
            .unwrap();
        let mut updated = savings_details(account.bank_id);
        updated.title = account.title;
        updated.amount = account.amount;
        updated.currency = account.currency;
        updated.base_rate = account.base_rate;
        updated.rate_after_threshold = account.rate_after_threshold;
        updated.threshold_amount = account.threshold_amount;
        updated.opened_date = account.opened_date;
        updated.interest_accrual_date = account.interest_accrual_date;
        updated.term_type = account.term_type;
        updated.term_end_date = account.term_end_date;
        updated.interest_destination = account.interest_destination;
        updated.is_active = false;
        save_savings(&connection, Some(account.id), &updated).unwrap();

        assert_eq!(
            list_transfers_filtered(&connection, None, None, None, None, None, None, "")
                .unwrap()
                .len(),
            1
        );
        let rejected = transfer_details(
            TransferOperationType::Transfer,
            TransferEndpoint::Card(first_card),
            TransferEndpoint::Savings(savings_id),
            "1",
        );
        assert!(matches!(
            save_transfer(&connection, None, &rejected),
            Err(DbError::Domain(DomainError::TransferSavingsInactive))
        ));
    }

    #[test]
    fn upgrading_from_v11_creates_transfer_schema_without_losing_data() {
        let directory = tempfile::tempdir().unwrap();
        let database_path = directory.path().join("data.db");
        drop(create_legacy_database(&database_path, 11));

        let connection = initialize(&database_path).unwrap();
        let version: i64 = connection
            .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(version, MIGRATIONS.last().unwrap().version);
        let transfer_table: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'transfers'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(transfer_table, 1);
        assert_eq!(
            get_app_setting(&connection, "theme").unwrap(),
            Some("dark".to_owned())
        );
    }

    #[test]
    fn transfers_do_not_create_income_or_expense_report_rows() {
        let (directory, connection, first_card, _, savings_id) = transfer_fixture();
        let details = transfer_details(
            TransferOperationType::Transfer,
            TransferEndpoint::Card(first_card),
            TransferEndpoint::Savings(savings_id),
            "10",
        );
        save_transfer(&connection, None, &details).unwrap();
        drop(connection);

        let transactions =
            load_analysis_transactions(&directory.path().join("data.db"), None, None, None)
                .unwrap();
        assert!(transactions.is_empty());
    }
    #[test]
    fn v16_creates_regular_column_with_default_and_check() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        let version: i64 = connection
            .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(version, MIGRATIONS.last().unwrap().version);

        connection
            .execute(
                "INSERT INTO expense_categories (name) VALUES ('По умолчанию')",
                [],
            )
            .unwrap();
        let default: bool = connection
            .query_row(
                "SELECT is_regular FROM expense_categories WHERE name = 'По умолчанию'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!default);
        assert!(connection
            .execute(
                "INSERT INTO expense_categories (name, is_regular) VALUES ('Недопустимо', 2)",
                []
            )
            .is_err());
        assert!(connection
            .execute(
                "INSERT INTO expense_categories (name, is_regular) VALUES ('Недопустимо', -1)",
                []
            )
            .is_err());
        assert!(connection
            .prepare("SELECT is_regular FROM income_categories")
            .is_err());
    }

    #[test]
    fn v16_upgrade_from_v1_and_v15_preserves_history_and_data() {
        for version in [1, 15] {
            let directory = tempfile::tempdir().unwrap();
            let database_path = directory.path().join("data.db");
            drop(create_legacy_database(&database_path, version));

            let connection = initialize(&database_path).unwrap();
            let max_version: i64 = connection
                .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
                    row.get(0)
                })
                .unwrap();
            let migration_count: i64 = connection
                .query_row("SELECT COUNT(*) FROM schema_migrations", [], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(max_version, 17);
            assert_eq!(migration_count, MIGRATIONS.len() as i64);
            assert_eq!(migration_backup_count(directory.path()), 1);

            let income_count: i64 = connection
                .query_row("SELECT COUNT(*) FROM income_categories", [], |row| {
                    row.get(0)
                })
                .unwrap();
            let expense_count: i64 = connection
                .query_row("SELECT COUNT(*) FROM expense_categories", [], |row| {
                    row.get(0)
                })
                .unwrap();
            let transaction_count: i64 = connection
                .query_row("SELECT COUNT(*) FROM expenses", [], |row| row.get(0))
                .unwrap();
            assert_eq!(income_count, if version == 15 { 1 } else { 0 });
            assert_eq!(expense_count, if version == 15 { 1 } else { 0 });
            assert_eq!(transaction_count, if version == 15 { 1 } else { 0 });

            if version == 15 {
                let regular: bool = connection
                    .query_row(
                        "SELECT is_regular FROM expense_categories WHERE name = 'Дом'",
                        [],
                        |row| row.get(0),
                    )
                    .unwrap();
                assert!(!regular);
            }
        }
    }

    #[test]
    fn save_and_list_keeps_regular_flag_personal_to_each_category() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        let parent = save_category(
            &connection,
            TransactionKind::Expense,
            None,
            "Жильё",
            None,
            true,
            Some(true),
        )
        .unwrap();
        let child = save_category(
            &connection,
            TransactionKind::Expense,
            None,
            "Коммунальные услуги",
            Some(parent),
            true,
            Some(false),
        )
        .unwrap();
        save_category(
            &connection,
            TransactionKind::Income,
            None,
            "Зарплата",
            None,
            true,
            None,
        )
        .unwrap();

        let expenses = list_categories(&connection, TransactionKind::Expense, true).unwrap();
        assert_eq!(
            expenses
                .iter()
                .find(|category| category.id == parent)
                .unwrap()
                .is_regular,
            Some(true)
        );
        assert_eq!(
            expenses
                .iter()
                .find(|category| category.id == child)
                .unwrap()
                .is_regular,
            Some(false)
        );
        let incomes = list_categories(&connection, TransactionKind::Income, true).unwrap();
        assert!(incomes.iter().all(|category| category.is_regular.is_none()));

        assert!(matches!(
            save_category(
                &connection,
                TransactionKind::Income,
                None,
                "Премия",
                None,
                true,
                Some(true),
            ),
            Err(DbError::InvalidCategoryRegularFlag)
        ));

        save_category(
            &connection,
            TransactionKind::Expense,
            Some(parent),
            "Жильё и ремонт",
            None,
            true,
            Some(false),
        )
        .unwrap();
        let expenses = list_categories(&connection, TransactionKind::Expense, true).unwrap();
        assert_eq!(
            expenses
                .iter()
                .find(|category| category.id == parent)
                .unwrap()
                .is_regular,
            Some(false)
        );
        assert_eq!(
            expenses
                .iter()
                .find(|category| category.id == child)
                .unwrap()
                .is_regular,
            Some(false)
        );
    }

    #[test]
    fn load_analysis_transactions_reads_regular_flag_from_each_category() {
        let directory = tempfile::tempdir().unwrap();
        let database_path = directory.path().join("data.db");
        let connection = initialize(&database_path).unwrap();
        let regular = save_category(
            &connection,
            TransactionKind::Expense,
            None,
            "Аренда",
            None,
            true,
            Some(true),
        )
        .unwrap();
        let ordinary = save_category(
            &connection,
            TransactionKind::Expense,
            None,
            "Питание",
            None,
            true,
            Some(false),
        )
        .unwrap();
        let income = save_category(
            &connection,
            TransactionKind::Income,
            None,
            "Зарплата",
            None,
            true,
            None,
        )
        .unwrap();
        let day = NaiveDate::from_ymd_opt(2027, 1, 15).unwrap();
        for (kind, category_id, amount) in [
            (TransactionKind::Expense, regular, 10),
            (TransactionKind::Expense, ordinary, 20),
            (TransactionKind::Income, income, 30),
        ] {
            save_transaction(
                &connection,
                kind,
                None,
                day,
                category_id,
                Decimal::from(amount),
                Currency::Rub,
                "",
            )
            .unwrap();
        }
        drop(connection);

        let transactions = load_analysis_transactions(&database_path, None, None, None).unwrap();
        assert_eq!(transactions.len(), 3);
        assert!(transactions
            .iter()
            .any(|entry| entry.amount == Decimal::from(10) && entry.is_regular));
        assert!(transactions
            .iter()
            .any(|entry| entry.amount == Decimal::from(20) && !entry.is_regular));
        assert!(transactions
            .iter()
            .any(|entry| entry.kind == TransactionKind::Income && !entry.is_regular));
    }

    #[test]
    fn regular_totals_do_not_inherit_parent_flags_and_respect_filters() {
        let directory = tempfile::tempdir().unwrap();
        let database_path = directory.path().join("data.db");
        let connection = initialize(&database_path).unwrap();
        let marked_parent = save_category(
            &connection,
            TransactionKind::Expense,
            None,
            "Жильё",
            None,
            true,
            Some(true),
        )
        .unwrap();
        let unmarked_child = save_category(
            &connection,
            TransactionKind::Expense,
            None,
            "Коммунальные услуги",
            Some(marked_parent),
            true,
            Some(false),
        )
        .unwrap();
        let unmarked_parent = save_category(
            &connection,
            TransactionKind::Expense,
            None,
            "Транспорт",
            None,
            true,
            Some(false),
        )
        .unwrap();
        let marked_child = save_category(
            &connection,
            TransactionKind::Expense,
            None,
            "Такси",
            Some(unmarked_parent),
            true,
            Some(true),
        )
        .unwrap();
        save_category(
            &connection,
            TransactionKind::Income,
            None,
            "Зарплата",
            None,
            true,
            None,
        )
        .unwrap();

        let january = |day| NaiveDate::from_ymd_opt(2027, 1, day).unwrap();
        for (category_id, day, amount, currency) in [
            (marked_parent, 5, 10, Currency::Rub),
            (unmarked_child, 10, 20, Currency::Rub),
            (unmarked_parent, 15, 30, Currency::Rub),
            (marked_child, 20, 40, Currency::Rub),
            (marked_parent, 25, 5, Currency::Usd),
            (marked_child, 26, 7, Currency::Usd),
        ] {
            save_transaction(
                &connection,
                TransactionKind::Expense,
                None,
                january(day),
                category_id,
                Decimal::from(amount),
                currency,
                "",
            )
            .unwrap();
        }
        save_transaction(
            &connection,
            TransactionKind::Expense,
            None,
            NaiveDate::from_ymd_opt(2027, 2, 1).unwrap(),
            marked_parent,
            Decimal::from(500),
            Currency::Rub,
            "",
        )
        .unwrap();
        drop(connection);

        let from = NaiveDate::from_ymd_opt(2027, 1, 1);
        let to = NaiveDate::from_ymd_opt(2027, 1, 31);

        let marked_branch = summarize_analysis(
            &load_analysis_transactions_by_category(
                &database_path,
                from,
                to,
                None,
                Some(marked_parent),
            )
            .unwrap(),
        )
        .unwrap();
        let total = marked_branch
            .totals
            .iter()
            .find(|total| total.currency == Currency::Rub)
            .unwrap();
        assert_eq!(total.amount, Decimal::from(30));
        assert_eq!(total.regular.as_ref().unwrap().amount, Decimal::from(10));
        assert_eq!(total.regular.as_ref().unwrap().transaction_count, 1);

        let unmarked_branch = summarize_analysis(
            &load_analysis_transactions_by_category(
                &database_path,
                from,
                to,
                None,
                Some(unmarked_parent),
            )
            .unwrap(),
        )
        .unwrap();
        let total = unmarked_branch
            .totals
            .iter()
            .find(|total| total.currency == Currency::Rub)
            .unwrap();
        assert_eq!(total.amount, Decimal::from(70));
        assert_eq!(total.regular.as_ref().unwrap().amount, Decimal::from(40));

        let all = summarize_analysis(
            &load_analysis_transactions(&database_path, from, to, None).unwrap(),
        )
        .unwrap();
        let rub = all
            .totals
            .iter()
            .find(|total| total.kind == TransactionKind::Expense && total.currency == Currency::Rub)
            .unwrap();
        assert_eq!(rub.amount, Decimal::from(100));
        assert_eq!(rub.regular.as_ref().unwrap().amount, Decimal::from(50));
        assert_eq!(
            rub.regular.as_ref().unwrap().share_percent,
            Decimal::from(50)
        );
        let usd = all
            .totals
            .iter()
            .find(|total| total.kind == TransactionKind::Expense && total.currency == Currency::Usd)
            .unwrap();
        assert_eq!(usd.amount, Decimal::from(12));
        assert_eq!(usd.regular.as_ref().unwrap().amount, Decimal::from(12));
        assert_eq!(
            usd.regular.as_ref().unwrap().share_percent,
            Decimal::from(100)
        );
    }

    #[test]
    fn transaction_list_regular_filter_uses_current_category_flag() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        let regular_category = save_category(
            &connection,
            TransactionKind::Expense,
            None,
            "Аренда",
            None,
            true,
            Some(true),
        )
        .unwrap();
        let ordinary_category = save_category(
            &connection,
            TransactionKind::Expense,
            None,
            "Питание",
            None,
            true,
            Some(false),
        )
        .unwrap();
        let income_category = save_category(
            &connection,
            TransactionKind::Income,
            None,
            "Зарплата",
            None,
            true,
            None,
        )
        .unwrap();
        let date = NaiveDate::from_ymd_opt(2027, 2, 10).unwrap();
        let regular_id = save_transaction(
            &connection,
            TransactionKind::Expense,
            None,
            date,
            regular_category,
            Decimal::from(10),
            Currency::Rub,
            "",
        )
        .unwrap();
        let ordinary_id = save_transaction(
            &connection,
            TransactionKind::Expense,
            None,
            date,
            ordinary_category,
            Decimal::from(20),
            Currency::Rub,
            "",
        )
        .unwrap();
        let income_id = save_transaction(
            &connection,
            TransactionKind::Income,
            None,
            date,
            income_category,
            Decimal::from(30),
            Currency::Rub,
            "",
        )
        .unwrap();

        let all = list_transactions_filtered_by_regular(
            &connection,
            TransactionKind::Expense,
            None,
            None,
            None,
            None,
            "",
            None,
            PaymentDocumentFilter::All,
            None,
            RegularExpenseFilter::All,
        )
        .unwrap();
        assert_eq!(
            all.iter().map(|row| row.id).collect::<Vec<_>>(),
            [ordinary_id, regular_id]
        );
        assert!(
            all.iter()
                .find(|row| row.id == regular_id)
                .unwrap()
                .is_regular
        );
        assert!(
            !all.iter()
                .find(|row| row.id == ordinary_id)
                .unwrap()
                .is_regular
        );

        let regular = list_transactions_filtered_by_regular(
            &connection,
            TransactionKind::Expense,
            None,
            None,
            None,
            None,
            "",
            None,
            PaymentDocumentFilter::All,
            None,
            RegularExpenseFilter::Regular,
        )
        .unwrap();
        assert_eq!(
            regular.iter().map(|row| row.id).collect::<Vec<_>>(),
            [regular_id]
        );

        let not_regular = list_transactions_filtered_by_regular(
            &connection,
            TransactionKind::Expense,
            None,
            None,
            None,
            None,
            "",
            None,
            PaymentDocumentFilter::All,
            None,
            RegularExpenseFilter::NotRegular,
        )
        .unwrap();
        assert_eq!(
            not_regular.iter().map(|row| row.id).collect::<Vec<_>>(),
            [ordinary_id]
        );

        let incomes = list_transactions_filtered_by_regular(
            &connection,
            TransactionKind::Income,
            None,
            None,
            None,
            None,
            "",
            None,
            PaymentDocumentFilter::All,
            None,
            RegularExpenseFilter::Regular,
        )
        .unwrap();
        assert_eq!(
            incomes.iter().map(|row| row.id).collect::<Vec<_>>(),
            [income_id]
        );
        assert!(!incomes[0].is_regular);
    }

    #[test]
    fn regular_filter_combines_with_category_card_and_place_filters() {
        let directory = tempfile::tempdir().unwrap();
        let connection = initialize(&directory.path().join("data.db")).unwrap();
        let bank_id = save_bank(&connection, None, "Банк", "").unwrap();
        let mut card_details = payment_document_details(bank_id);
        card_details.currency = Some(Currency::Rub);
        let card_id = save_payment_document(&connection, None, &card_details).unwrap();
        let place_id = save_expense_place(&connection, None, "Магазин", None).unwrap();
        let regular_category = save_category(
            &connection,
            TransactionKind::Expense,
            None,
            "Регулярное",
            None,
            true,
            Some(true),
        )
        .unwrap();
        let ordinary_category = save_category(
            &connection,
            TransactionKind::Expense,
            None,
            "Обычное",
            None,
            true,
            Some(false),
        )
        .unwrap();
        let date = NaiveDate::from_ymd_opt(2027, 3, 5).unwrap();
        for (category_id, comment) in [(regular_category, "нужное"), (ordinary_category, "другое")]
        {
            save_transaction_with_card_and_rate_effect_and_place(
                &connection,
                TransactionKind::Expense,
                None,
                date,
                category_id,
                Decimal::ONE,
                Currency::Rub,
                comment,
                Some(card_id),
                false,
                Some(place_id),
            )
            .unwrap();
        }

        let filtered = list_transactions_filtered_by_regular(
            &connection,
            TransactionKind::Expense,
            None,
            None,
            Some(vec![regular_category]),
            Some(Currency::Rub),
            "",
            Some(bank_id),
            PaymentDocumentFilter::Card(card_id),
            Some(place_id),
            RegularExpenseFilter::Regular,
        )
        .unwrap();

        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].category_id, regular_category);
        assert!(filtered[0].is_regular);
    }

    fn slice_query(kind: TransactionKind, slice: AnalysisSlice) -> AnalysisSliceQuery {
        AnalysisSliceQuery {
            kind,
            slice,
            from: None,
            to: None,
            category_ids: None,
            currency: None,
            search: String::new(),
            bank_id: None,
            payment_document_filter: PaymentDocumentFilter::All,
            expense_place_id: None,
            regular_filter: RegularExpenseFilter::All,
        }
    }

    #[test]
    fn analysis_slice_report_groups_by_stable_ids_and_keeps_currencies_separate() {
        let directory = tempfile::tempdir().unwrap();
        let database_path = directory.path().join("data.db");
        let connection = initialize(&database_path).unwrap();
        let bank_id = save_bank(&connection, None, "Банк", "").unwrap();
        let first_category = save_category(
            &connection,
            TransactionKind::Expense,
            None,
            "Одинаково",
            None,
            true,
            Some(true),
        )
        .unwrap();
        let second_category = save_category(
            &connection,
            TransactionKind::Expense,
            None,
            "Одинаково",
            None,
            true,
            Some(false),
        )
        .unwrap();
        let mut card = payment_document_details(bank_id);
        card.name = Some("Карта".to_owned());
        card.amount = Decimal::from(1000);
        card.currency = Some(Currency::Rub);
        let card_id = save_payment_document(&connection, None, &card).unwrap();
        let date = NaiveDate::from_ymd_opt(2026, 11, 21).unwrap();
        save_transaction_with_card(
            &connection,
            TransactionKind::Expense,
            None,
            date,
            first_category,
            Decimal::from_str("10.25").unwrap(),
            Currency::Rub,
            "",
            Some(card_id),
        )
        .unwrap();
        save_transaction(
            &connection,
            TransactionKind::Expense,
            None,
            date,
            second_category,
            Decimal::from_str("5.75").unwrap(),
            Currency::Rub,
            "",
        )
        .unwrap();

        let overall = load_analysis_slice_report(
            &database_path,
            &slice_query(TransactionKind::Expense, AnalysisSlice::Overall),
        )
        .unwrap();
        assert_eq!(overall.totals[0].amount, Decimal::from(16));
        assert_eq!(overall.totals[0].transaction_count, 2);
        assert_eq!(
            overall.regular_totals[0].amount,
            Decimal::from_str("10.25").unwrap()
        );
        assert_eq!(overall.regular_totals[0].transaction_count, 1);
        assert_eq!(overall.rows.len(), 2);

        let mut non_regular_query = slice_query(TransactionKind::Expense, AnalysisSlice::Overall);
        non_regular_query.regular_filter = RegularExpenseFilter::NotRegular;
        let non_regular = load_analysis_slice_report(&database_path, &non_regular_query).unwrap();
        assert_eq!(
            non_regular.totals[0].amount,
            Decimal::from_str("5.75").unwrap()
        );
        assert_eq!(non_regular.regular_totals, overall.regular_totals);

        let cards = load_analysis_slice_report(
            &database_path,
            &slice_query(TransactionKind::Expense, AnalysisSlice::Cards),
        )
        .unwrap();
        assert_eq!(cards.rows.len(), 2);
        assert!(cards.rows.iter().any(
            |row| row.group_id == card_id && row.amount == Decimal::from_str("10.25").unwrap()
        ));
        assert!(cards
            .rows
            .iter()
            .any(|row| row.group_id == 0 && row.amount == Decimal::from_str("5.75").unwrap()));

        let currency = load_analysis_slice_report(
            &database_path,
            &slice_query(TransactionKind::Expense, AnalysisSlice::Currency),
        )
        .unwrap();
        assert_eq!(currency.rows.len(), 1);
        assert_eq!(currency.rows[0].amount, Decimal::from(16));
        assert_eq!(currency.rows[0].share_percent, Decimal::from(100));
    }

    #[test]
    fn deposit_analysis_slice_uses_only_journal_sides_and_respects_filters() {
        let directory = tempfile::tempdir().unwrap();
        let database_path = directory.path().join("data.db");
        let connection = initialize(&database_path).unwrap();
        let bank_id = save_bank(&connection, None, "Банк вклада", "").unwrap();
        let other_bank = save_bank(&connection, None, "Другой банк", "").unwrap();
        let mut card = payment_document_details(bank_id);
        card.name = Some("Карта".to_owned());
        card.amount = Decimal::from(1000);
        card.currency = Some(Currency::Rub);
        let card_id = save_payment_document(&connection, None, &card).unwrap();
        let mut savings = savings_details(bank_id);
        savings.title = "Резерв".to_owned();
        savings.amount = Decimal::from(1000);
        savings.currency = Some(Currency::Rub);
        let savings_id = save_savings(&connection, None, &savings).unwrap();

        let mut external_top_up = transfer_details(
            TransferOperationType::TopUp,
            TransferEndpoint::External,
            TransferEndpoint::Savings(savings_id),
            "5",
        );
        external_top_up.comment = None;
        save_transfer(&connection, None, &external_top_up).unwrap();
        let mut card_top_up = transfer_details(
            TransferOperationType::Transfer,
            TransferEndpoint::Card(card_id),
            TransferEndpoint::Savings(savings_id),
            "10",
        );
        card_top_up.comment = None;
        save_transfer(&connection, None, &card_top_up).unwrap();
        let mut withdrawal = transfer_details(
            TransferOperationType::Withdrawal,
            TransferEndpoint::Savings(savings_id),
            TransferEndpoint::Cash,
            "3",
        );
        withdrawal.comment = None;
        save_transfer(&connection, None, &withdrawal).unwrap();

        let incoming = load_analysis_slice_report(
            &database_path,
            &slice_query(TransactionKind::Income, AnalysisSlice::Deposits),
        )
        .unwrap();
        assert_eq!(incoming.totals[0].amount, Decimal::from(15));
        assert_eq!(incoming.totals[0].transaction_count, 2);
        assert_eq!(incoming.rows.len(), 1);
        assert_eq!(incoming.rows[0].group_id, savings_id);
        assert_eq!(incoming.rows[0].group_name, "Резерв");

        let outgoing = load_analysis_slice_report(
            &database_path,
            &slice_query(TransactionKind::Expense, AnalysisSlice::Deposits),
        )
        .unwrap();
        assert_eq!(outgoing.totals[0].amount, Decimal::from(3));
        assert_eq!(outgoing.totals[0].transaction_count, 1);

        let mut by_card = slice_query(TransactionKind::Income, AnalysisSlice::Deposits);
        by_card.payment_document_filter = PaymentDocumentFilter::Card(card_id);
        assert_eq!(
            load_analysis_slice_report(&database_path, &by_card)
                .unwrap()
                .totals[0]
                .amount,
            Decimal::from(10)
        );
        let mut without_card = slice_query(TransactionKind::Income, AnalysisSlice::Deposits);
        without_card.payment_document_filter = PaymentDocumentFilter::WithoutCard;
        assert_eq!(
            load_analysis_slice_report(&database_path, &without_card)
                .unwrap()
                .totals[0]
                .amount,
            Decimal::from(5)
        );
        let mut other_bank_query = slice_query(TransactionKind::Income, AnalysisSlice::Deposits);
        other_bank_query.bank_id = Some(other_bank);
        assert!(
            load_analysis_slice_report(&database_path, &other_bank_query)
                .unwrap()
                .rows
                .is_empty()
        );

        let ordinary_income = load_analysis_slice_report(
            &database_path,
            &slice_query(TransactionKind::Income, AnalysisSlice::Overall),
        )
        .unwrap();
        assert!(ordinary_income.rows.is_empty());
    }
    #[test]
    fn dated_analysis_transactions_keep_inclusive_dates_and_category_descendants() {
        let directory = tempfile::tempdir().unwrap();
        let database_path = directory.path().join("data.db");
        let connection = initialize(&database_path).unwrap();
        let root = save_category(
            &connection,
            TransactionKind::Expense,
            None,
            "Транспорт",
            None,
            true,
            Some(false),
        )
        .unwrap();
        let child = save_category(
            &connection,
            TransactionKind::Expense,
            Some(root),
            "Такси",
            None,
            true,
            Some(false),
        )
        .unwrap();
        for (day, category_id, amount) in [
            (1, root, 10),
            (15, child, 5),
            (28, child, 7),
            (29, child, 99),
        ] {
            save_transaction(
                &connection,
                TransactionKind::Expense,
                None,
                NaiveDate::from_ymd_opt(2026, 1, day).unwrap(),
                category_id,
                Decimal::from(amount),
                Currency::Rub,
                "",
            )
            .unwrap();
        }

        let rows = load_dated_analysis_transactions_by_category(
            &database_path,
            Some(NaiveDate::from_ymd_opt(2026, 1, 1).unwrap()),
            Some(NaiveDate::from_ymd_opt(2026, 1, 28).unwrap()),
            None,
            Some(root),
        )
        .unwrap();

        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].date, NaiveDate::from_ymd_opt(2026, 1, 1).unwrap());
        assert_eq!(rows[0].transaction.amount, Decimal::from(10));
        assert_eq!(rows[2].date, NaiveDate::from_ymd_opt(2026, 1, 28).unwrap());
        assert_eq!(rows[2].transaction.category_id, child);
    }

    #[test]
    #[ignore = "synthetic 100k-row comparison check; run explicitly in release mode"]
    fn comparison_reads_two_periods_100k_rows_within_one_second() {
        let directory = tempfile::tempdir().unwrap();
        let database_path = directory.path().join("data.db");
        let connection = initialize(&database_path).unwrap();
        let category_id = save_category(
            &connection,
            TransactionKind::Expense,
            None,
            "Покупки",
            None,
            true,
            Some(false),
        )
        .unwrap();
        let transaction = connection.unchecked_transaction().unwrap();
        {
            let mut statement = transaction
                .prepare(
                    "INSERT INTO expenses (date, category_id, amount, currency, comment)
                     VALUES (?1, ?2, '1.01', 'RUB', '')",
                )
                .unwrap();
            for (month, days) in [("10", 31u32), ("11", 30)] {
                for day in 1..=days {
                    let date = format!("2026-{month}-{day:02}");
                    for _ in 0..1613 {
                        statement.execute(params![date, category_id]).unwrap();
                    }
                }
            }
        }
        transaction.commit().unwrap();

        let started = Instant::now();
        let a = load_dated_analysis_transactions_by_category(
            &database_path,
            Some(NaiveDate::from_ymd_opt(2026, 10, 1).unwrap()),
            Some(NaiveDate::from_ymd_opt(2026, 10, 31).unwrap()),
            None,
            Some(category_id),
        )
        .unwrap();
        let b = load_dated_analysis_transactions_by_category(
            &database_path,
            Some(NaiveDate::from_ymd_opt(2026, 11, 1).unwrap()),
            Some(NaiveDate::from_ymd_opt(2026, 11, 30).unwrap()),
            None,
            Some(category_id),
        )
        .unwrap();
        let elapsed = started.elapsed();
        let report =
            finance_core::compare_periods(&a, &b, TransactionKind::Expense, Currency::Rub).unwrap();
        eprintln!("two comparison periods: {elapsed:?}");
        assert_eq!(a.len() + b.len(), 98_393);
        assert_eq!(
            report.total.amount_a,
            Decimal::from(1613 * 31)
                .checked_mul(Decimal::new(101, 2))
                .unwrap()
        );
        assert!(elapsed.as_secs_f64() < 1.0, "reads took {elapsed:?}");
    }

    #[test]
    #[ignore = "synthetic 100k-row performance check; run explicitly in release mode"]
    fn analysis_slice_report_filters_100k_rows_within_one_second() {
        let directory = tempfile::tempdir().unwrap();
        let database_path = directory.path().join("data.db");
        let connection = initialize(&database_path).unwrap();
        let category_id = save_category(
            &connection,
            TransactionKind::Income,
            None,
            "Зарплата",
            None,
            true,
            None,
        )
        .unwrap();
        let transaction = connection.unchecked_transaction().unwrap();
        {
            let mut statement = transaction
                .prepare(
                    "INSERT INTO incomes (date, category_id, amount, currency, comment)
                     VALUES (?1, ?2, '1.01', 'RUB', '')",
                )
                .unwrap();
            for day in 1..=28 {
                let date = format!("2026-11-{day:02}");
                for _ in 0..3572 {
                    statement.execute(params![date, category_id]).unwrap();
                }
            }
        }
        transaction.commit().unwrap();

        let mut query = slice_query(TransactionKind::Income, AnalysisSlice::Overall);
        query.from = Some(NaiveDate::from_ymd_opt(2026, 11, 1).unwrap());
        query.to = Some(NaiveDate::from_ymd_opt(2026, 11, 30).unwrap());
        let started = Instant::now();
        let report = load_analysis_slice_report(&database_path, &query).unwrap();
        let elapsed = started.elapsed();
        eprintln!("100000 rows: {elapsed:?}");
        assert_eq!(report.totals[0].transaction_count, 100_016);
        assert!(elapsed.as_secs_f64() < 1.0, "report took {elapsed:?}");
    }
    #[test]
    fn operation_templates_crud_preserves_optional_values_and_search() {
        let directory = tempfile::tempdir().unwrap();
        let database = initialize(&directory.path().join("data.db")).unwrap();
        let category_id = save_category(
            &database,
            TransactionKind::Expense,
            None,
            "Продукты",
            None,
            false,
            None,
        )
        .unwrap();
        let place_id = save_expense_place(&database, None, "Дикси", Some("у дома")).unwrap();
        let details = OperationTemplateDetails {
            kind: TransactionKind::Expense,
            name: "Дикси".to_owned(),
            operation_date: NaiveDate::from_ymd_opt(2026, 12, 9),
            amount: Some(Decimal::from_str("1500.50").unwrap()),
            currency: Some(Currency::Rub),
            income_category_id: None,
            expense_category_id: Some(category_id),
            payment_document_id: None,
            expense_place_id: Some(place_id),
            affects_deposit_rate: Some(false),
            comment: Some("Продукты рядом с домом".to_owned()),
        };

        let id = save_operation_template(&database, None, &details).unwrap();
        let rows =
            list_operation_templates(&database, Some(TransactionKind::Expense), "дикс").unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, id);
        assert_eq!(rows[0].amount, Some(Decimal::from_str("1500.50").unwrap()));
        assert_eq!(rows[0].currency, Some(Currency::Rub));
        assert_eq!(rows[0].expense_category_id, Some(category_id));
        assert_eq!(rows[0].expense_place_id, Some(place_id));
        assert_eq!(rows[0].affects_deposit_rate, Some(false));

        let mut updated = details.clone();
        updated.name = "Дикси рядом".to_owned();
        updated.amount = None;
        updated.comment = None;
        save_operation_template(&database, Some(id), &updated).unwrap();

        let rows = list_operation_templates(&database, None, "").unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "Дикси рядом");
        assert_eq!(rows[0].amount, None);
        assert_eq!(rows[0].comment, None);
        assert_eq!(rows[0].expense_place_id, Some(place_id));

        delete_operation_template(&database, id).unwrap();
        assert!(list_operation_templates(&database, None, "")
            .unwrap()
            .is_empty());
    }

    #[test]
    fn operation_templates_reject_missing_values_and_kind_mismatch() {
        let directory = tempfile::tempdir().unwrap();
        let database = initialize(&directory.path().join("data.db")).unwrap();
        let empty = OperationTemplateDetails {
            kind: TransactionKind::Expense,
            name: "Пустой".to_owned(),
            operation_date: None,
            amount: None,
            currency: None,
            income_category_id: None,
            expense_category_id: None,
            payment_document_id: None,
            expense_place_id: None,
            affects_deposit_rate: None,
            comment: None,
        };
        let mut mismatched = empty.clone();
        mismatched.name = "Несовместимый".to_owned();
        mismatched.income_category_id = Some(1);

        assert!(save_operation_template(&database, None, &empty).is_err());
        assert!(save_operation_template(&database, None, &mismatched).is_err());
        assert!(list_operation_templates(&database, None, "")
            .unwrap()
            .is_empty());
    }
}
