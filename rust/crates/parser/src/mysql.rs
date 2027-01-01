// Made by rust/reference/parser/gen from TiDB's parser (Apache-2.0). Do not change by hand.

//! Numbers of MySQL: types, flags of columns, character sets.

pub const AUTO_INCREMENT_FLAG: u64 = 512;
pub const BIN_CMP_FLAG: u64 = 131072;
pub const BINARY_FLAG: u64 = 128;
pub const BLOB_FLAG: u64 = 16;
pub const CLIENT_LONG_FLAG: u64 = 4;
pub const DROP_COLUMN_INDEX_FLAG: u64 = 4194304;
pub const ENUM_FLAG: u64 = 256;
pub const ENUM_SET_AS_INT_FLAG: u64 = 2097152;
pub const GENERATED_COLUMN_FLAG: u64 = 8388608;
pub const GROUP_FLAG: u64 = 32768;
pub const IS_BOOLEAN_FLAG: u64 = 524288;
pub const MODE_ANSI: u64 = 262144;
pub const MODE_ANSI_QUOTES: u64 = 4;
pub const MODE_ALLOW_INVALID_DATES: u64 = 4294967296;
pub const MODE_DB2: u64 = 2048;
pub const MODE_ERROR_FOR_DIVISION_BY_ZERO: u64 = 67108864;
pub const MODE_HIGH_NOT_PRECEDENCE: u64 = 536870912;
pub const MODE_IGNORE_SPACE: u64 = 8;
pub const MODE_INVALID_DATES: u64 = 33554432;
pub const MODE_MAXDB: u64 = 4096;
pub const MODE_MS_SQL: u64 = 1024;
pub const MODE_MY_SQL323: u64 = 65536;
pub const MODE_MY_SQL40: u64 = 131072;
pub const MODE_NO_AUTO_CREATE_USER: u64 = 268435456;
pub const MODE_NO_AUTO_VALUE_ON_ZERO: u64 = 524288;
pub const MODE_NO_BACKSLASH_ESCAPES: u64 = 1048576;
pub const MODE_NO_DIR_IN_CREATE: u64 = 128;
pub const MODE_NO_ENGINE_SUBSTITUTION: u64 = 1073741824;
pub const MODE_NO_FIELD_OPTIONS: u64 = 32768;
pub const MODE_NO_KEY_OPTIONS: u64 = 8192;
pub const MODE_NO_TABLE_OPTIONS: u64 = 16384;
pub const MODE_NO_UNSIGNED_SUBTRACTION: u64 = 64;
pub const MODE_NO_ZERO_DATE: u64 = 16777216;
pub const MODE_NO_ZERO_IN_DATE: u64 = 8388608;
pub const MODE_NONE: u64 = 0;
pub const MODE_NOT_USED: u64 = 16;
pub const MODE_ONLY_FULL_GROUP_BY: u64 = 32;
pub const MODE_ORACLE: u64 = 512;
pub const MODE_PAD_CHAR_TO_FULL_LENGTH: u64 = 2147483648;
pub const MODE_PIPES_AS_CONCAT: u64 = 2;
pub const MODE_POSTGRE_SQL: u64 = 256;
pub const MODE_REAL_AS_FLOAT: u64 = 1;
pub const MODE_STRICT_ALL_TABLES: u64 = 4194304;
pub const MODE_STRICT_TRANS_TABLES: u64 = 2097152;
pub const MODE_TRADITIONAL: u64 = 134217728;
pub const MULTIPLE_KEY_FLAG: u64 = 8;
pub const NO_DEFAULT_VALUE_FLAG: u64 = 4096;
pub const NOT_NULL_FLAG: u64 = 1;
pub const NUM_FLAG: u64 = 32768;
pub const ON_UPDATE_NOW_FLAG: u64 = 8192;
pub const PARSE_TO_JSON_FLAG: u64 = 262144;
pub const PART_KEY_FLAG: u64 = 16384;
pub const PREVENT_NULL_INSERT_FLAG: u64 = 1048576;
pub const PRI_KEY_FLAG: u64 = 2;
pub const SET_FLAG: u64 = 2048;
pub const TIMESTAMP_FLAG: u64 = 1024;
pub const TYPE_BIT: u8 = 16;
pub const TYPE_BLOB: u8 = 252;
pub const TYPE_DATE: u8 = 10;
pub const TYPE_DATETIME: u8 = 12;
pub const TYPE_DOUBLE: u8 = 5;
pub const TYPE_DURATION: u8 = 11;
pub const TYPE_ENUM: u8 = 247;
pub const TYPE_FLOAT: u8 = 4;
pub const TYPE_GEOMETRY: u8 = 255;
pub const TYPE_INT24: u8 = 9;
pub const TYPE_JSON: u8 = 245;
pub const TYPE_LONG: u8 = 3;
pub const TYPE_LONG_BLOB: u8 = 251;
pub const TYPE_LONGLONG: u8 = 8;
pub const TYPE_MEDIUM_BLOB: u8 = 250;
pub const TYPE_NEW_DATE: u8 = 14;
pub const TYPE_NEW_DECIMAL: u8 = 246;
pub const TYPE_NO_CACHE: u8 = 255;
pub const TYPE_NULL: u8 = 6;
pub const TYPE_SET: u8 = 248;
pub const TYPE_SHORT: u8 = 2;
pub const TYPE_STRING: u8 = 254;
pub const TYPE_TIDB_VECTOR_FLOAT32: u8 = 225;
pub const TYPE_TIMESTAMP: u8 = 7;
pub const TYPE_TINY: u8 = 1;
pub const TYPE_TINY_BLOB: u8 = 249;
pub const TYPE_UNSPECIFIED: u8 = 0;
pub const TYPE_VAR_STRING: u8 = 253;
pub const TYPE_VARCHAR: u8 = 15;
pub const TYPE_YEAR: u8 = 13;
pub const UNDER_SCORE_CHARSET_FLAG: u64 = 16777216;
pub const UNIQUE_FLAG: u64 = 65536;
pub const UNIQUE_KEY_FLAG: u64 = 4;
pub const UNSIGNED_FLAG: u64 = 32;
pub const ZEROFILL_FLAG: u64 = 64;

/// Default lengths and numbers of decimals of types in CAST.
pub(crate) static CAST_LENGTHS: &[(u8, i64, i64)] = &[
    (254, 0, -1),
    (10, 10, 0),
    (12, 19, 0),
    (246, 10, 0),
    (11, 10, 0),
    (8, 22, 0),
    (5, 22, -1),
    (4, 12, -1),
    (245, 4194304, 0),
];

/// Character sets that are supported: name and default collation.
pub(crate) static SUPPORTED_CHARSETS: &[(&str, &str)] = &[
    ("utf8", "utf8_bin"),
    ("utf8mb4", "utf8mb4_bin"),
    ("ascii", "ascii_bin"),
    ("latin1", "latin1_bin"),
    ("binary", "binary"),
    ("gbk", "gbk_bin"),
    ("gb18030", "gb18030_bin"),
];

/// All character sets: name and default collation.
pub(crate) static CHARSETS: &[(&str, &str)] = &[
    ("armscii8", "armscii8_general_ci"),
    ("ascii", "ascii_general_ci"),
    ("big5", "big5_chinese_ci"),
    ("binary", "binary"),
    ("cp1250", "cp1250_general_ci"),
    ("cp1251", "cp1251_general_ci"),
    ("cp1256", "cp1256_general_ci"),
    ("cp1257", "cp1257_general_ci"),
    ("cp850", "cp850_general_ci"),
    ("cp852", "cp852_general_ci"),
    ("cp866", "cp866_general_ci"),
    ("cp932", "cp932_japanese_ci"),
    ("dec8", "dec8_swedish_ci"),
    ("eucjpms", "eucjpms_japanese_ci"),
    ("euckr", "euckr_korean_ci"),
    ("gb18030", "gb18030_chinese_ci"),
    ("gb2312", "gb2312_chinese_ci"),
    ("gbk", "gbk_chinese_ci"),
    ("geostd8", "geostd8_general_ci"),
    ("greek", "greek_general_ci"),
    ("hebrew", "hebrew_general_ci"),
    ("hp8", "hp8_english_ci"),
    ("keybcs2", "keybcs2_general_ci"),
    ("koi8r", "koi8u_general_ci"),
    ("koi8u", "koi8r_general_ci"),
    ("latin1", "latin1_swedish_ci"),
    ("latin2", "latin2_general_ci"),
    ("latin5", "latin5_turkish_ci"),
    ("latin7", "latin7_general_ci"),
    ("macce", "macce_general_ci"),
    ("macroman", "macroman_general_ci"),
    ("sjis", "sjis_japanese_ci"),
    ("swe7", "swe7_swedish_ci"),
    ("tis620", "tis620_thai_ci"),
    ("ucs2", "ucs2_general_ci"),
    ("ujis", "ujis_japanese_ci"),
    ("utf16", "utf16_general_ci"),
    ("utf16le", "utf16le_general_ci"),
    ("utf32", "utf32_general_ci"),
    ("utf8", "utf8_general_ci"),
    ("utf8mb4", "utf8mb4_0900_ai_ci"),
];

/// Collations: name and character set.
pub(crate) static COLLATIONS: &[(&str, &str)] = &[
    ("big5_chinese_ci", "big5"),
    ("latin2_czech_cs", "latin2"),
    ("dec8_swedish_ci", "dec8"),
    ("cp850_general_ci", "cp850"),
    ("latin1_german1_ci", "latin1"),
    ("hp8_english_ci", "hp8"),
    ("koi8r_general_ci", "koi8r"),
    ("latin1_swedish_ci", "latin1"),
    ("latin2_general_ci", "latin2"),
    ("swe7_swedish_ci", "swe7"),
    ("ascii_general_ci", "ascii"),
    ("ujis_japanese_ci", "ujis"),
    ("sjis_japanese_ci", "sjis"),
    ("cp1251_bulgarian_ci", "cp1251"),
    ("latin1_danish_ci", "latin1"),
    ("hebrew_general_ci", "hebrew"),
    ("tis620_thai_ci", "tis620"),
    ("euckr_korean_ci", "euckr"),
    ("latin7_estonian_cs", "latin7"),
    ("latin2_hungarian_ci", "latin2"),
    ("koi8u_general_ci", "koi8u"),
    ("cp1251_ukrainian_ci", "cp1251"),
    ("gb2312_chinese_ci", "gb2312"),
    ("greek_general_ci", "greek"),
    ("cp1250_general_ci", "cp1250"),
    ("latin2_croatian_ci", "latin2"),
    ("gbk_chinese_ci", "gbk"),
    ("cp1257_lithuanian_ci", "cp1257"),
    ("latin5_turkish_ci", "latin5"),
    ("latin1_german2_ci", "latin1"),
    ("armscii8_general_ci", "armscii8"),
    ("utf8_general_ci", "utf8"),
    ("cp1250_czech_cs", "cp1250"),
    ("ucs2_general_ci", "ucs2"),
    ("cp866_general_ci", "cp866"),
    ("keybcs2_general_ci", "keybcs2"),
    ("macce_general_ci", "macce"),
    ("macroman_general_ci", "macroman"),
    ("cp852_general_ci", "cp852"),
    ("latin7_general_ci", "latin7"),
    ("latin7_general_cs", "latin7"),
    ("macce_bin", "macce"),
    ("cp1250_croatian_ci", "cp1250"),
    ("utf8mb4_general_ci", "utf8mb4"),
    ("utf8mb4_bin", "utf8mb4"),
    ("latin1_bin", "latin1"),
    ("latin1_general_ci", "latin1"),
    ("latin1_general_cs", "latin1"),
    ("cp1251_bin", "cp1251"),
    ("cp1251_general_ci", "cp1251"),
    ("cp1251_general_cs", "cp1251"),
    ("macroman_bin", "macroman"),
    ("utf16_general_ci", "utf16"),
    ("utf16_bin", "utf16"),
    ("utf16le_general_ci", "utf16le"),
    ("cp1256_general_ci", "cp1256"),
    ("cp1257_bin", "cp1257"),
    ("cp1257_general_ci", "cp1257"),
    ("utf32_general_ci", "utf32"),
    ("utf32_bin", "utf32"),
    ("utf16le_bin", "utf16le"),
    ("binary", "binary"),
    ("armscii8_bin", "armscii8"),
    ("ascii_bin", "ascii"),
    ("cp1250_bin", "cp1250"),
    ("cp1256_bin", "cp1256"),
    ("cp866_bin", "cp866"),
    ("dec8_bin", "dec8"),
    ("greek_bin", "greek"),
    ("hebrew_bin", "hebrew"),
    ("hp8_bin", "hp8"),
    ("keybcs2_bin", "keybcs2"),
    ("koi8r_bin", "koi8r"),
    ("koi8u_bin", "koi8u"),
    ("utf8_tolower_ci", "utf8"),
    ("latin2_bin", "latin2"),
    ("latin5_bin", "latin5"),
    ("latin7_bin", "latin7"),
    ("cp850_bin", "cp850"),
    ("cp852_bin", "cp852"),
    ("swe7_bin", "swe7"),
    ("utf8_bin", "utf8"),
    ("big5_bin", "big5"),
    ("euckr_bin", "euckr"),
    ("gb2312_bin", "gb2312"),
    ("gbk_bin", "gbk"),
    ("sjis_bin", "sjis"),
    ("tis620_bin", "tis620"),
    ("ucs2_bin", "ucs2"),
    ("ujis_bin", "ujis"),
    ("geostd8_general_ci", "geostd8"),
    ("geostd8_bin", "geostd8"),
    ("latin1_spanish_ci", "latin1"),
    ("cp932_japanese_ci", "cp932"),
    ("cp932_bin", "cp932"),
    ("eucjpms_japanese_ci", "eucjpms"),
    ("eucjpms_bin", "eucjpms"),
    ("cp1250_polish_ci", "cp1250"),
    ("utf16_unicode_ci", "utf16"),
    ("utf16_icelandic_ci", "utf16"),
    ("utf16_latvian_ci", "utf16"),
    ("utf16_romanian_ci", "utf16"),
    ("utf16_slovenian_ci", "utf16"),
    ("utf16_polish_ci", "utf16"),
    ("utf16_estonian_ci", "utf16"),
    ("utf16_spanish_ci", "utf16"),
    ("utf16_swedish_ci", "utf16"),
    ("utf16_turkish_ci", "utf16"),
    ("utf16_czech_ci", "utf16"),
    ("utf16_danish_ci", "utf16"),
    ("utf16_lithuanian_ci", "utf16"),
    ("utf16_slovak_ci", "utf16"),
    ("utf16_spanish2_ci", "utf16"),
    ("utf16_roman_ci", "utf16"),
    ("utf16_persian_ci", "utf16"),
    ("utf16_esperanto_ci", "utf16"),
    ("utf16_hungarian_ci", "utf16"),
    ("utf16_sinhala_ci", "utf16"),
    ("utf16_german2_ci", "utf16"),
    ("utf16_croatian_ci", "utf16"),
    ("utf16_unicode_520_ci", "utf16"),
    ("utf16_vietnamese_ci", "utf16"),
    ("ucs2_unicode_ci", "ucs2"),
    ("ucs2_icelandic_ci", "ucs2"),
    ("ucs2_latvian_ci", "ucs2"),
    ("ucs2_romanian_ci", "ucs2"),
    ("ucs2_slovenian_ci", "ucs2"),
    ("ucs2_polish_ci", "ucs2"),
    ("ucs2_estonian_ci", "ucs2"),
    ("ucs2_spanish_ci", "ucs2"),
    ("ucs2_swedish_ci", "ucs2"),
    ("ucs2_turkish_ci", "ucs2"),
    ("ucs2_czech_ci", "ucs2"),
    ("ucs2_danish_ci", "ucs2"),
    ("ucs2_lithuanian_ci", "ucs2"),
    ("ucs2_slovak_ci", "ucs2"),
    ("ucs2_spanish2_ci", "ucs2"),
    ("ucs2_roman_ci", "ucs2"),
    ("ucs2_persian_ci", "ucs2"),
    ("ucs2_esperanto_ci", "ucs2"),
    ("ucs2_hungarian_ci", "ucs2"),
    ("ucs2_sinhala_ci", "ucs2"),
    ("ucs2_german2_ci", "ucs2"),
    ("ucs2_croatian_ci", "ucs2"),
    ("ucs2_unicode_520_ci", "ucs2"),
    ("ucs2_vietnamese_ci", "ucs2"),
    ("ucs2_general_mysql500_ci", "ucs2"),
    ("utf32_unicode_ci", "utf32"),
    ("utf32_icelandic_ci", "utf32"),
    ("utf32_latvian_ci", "utf32"),
    ("utf32_romanian_ci", "utf32"),
    ("utf32_slovenian_ci", "utf32"),
    ("utf32_polish_ci", "utf32"),
    ("utf32_estonian_ci", "utf32"),
    ("utf32_spanish_ci", "utf32"),
    ("utf32_swedish_ci", "utf32"),
    ("utf32_turkish_ci", "utf32"),
    ("utf32_czech_ci", "utf32"),
    ("utf32_danish_ci", "utf32"),
    ("utf32_lithuanian_ci", "utf32"),
    ("utf32_slovak_ci", "utf32"),
    ("utf32_spanish2_ci", "utf32"),
    ("utf32_roman_ci", "utf32"),
    ("utf32_persian_ci", "utf32"),
    ("utf32_esperanto_ci", "utf32"),
    ("utf32_hungarian_ci", "utf32"),
    ("utf32_sinhala_ci", "utf32"),
    ("utf32_german2_ci", "utf32"),
    ("utf32_croatian_ci", "utf32"),
    ("utf32_unicode_520_ci", "utf32"),
    ("utf32_vietnamese_ci", "utf32"),
    ("utf8_unicode_ci", "utf8"),
    ("utf8_icelandic_ci", "utf8"),
    ("utf8_latvian_ci", "utf8"),
    ("utf8_romanian_ci", "utf8"),
    ("utf8_slovenian_ci", "utf8"),
    ("utf8_polish_ci", "utf8"),
    ("utf8_estonian_ci", "utf8"),
    ("utf8_spanish_ci", "utf8"),
    ("utf8_swedish_ci", "utf8"),
    ("utf8_turkish_ci", "utf8"),
    ("utf8_czech_ci", "utf8"),
    ("utf8_danish_ci", "utf8"),
    ("utf8_lithuanian_ci", "utf8"),
    ("utf8_slovak_ci", "utf8"),
    ("utf8_spanish2_ci", "utf8"),
    ("utf8_roman_ci", "utf8"),
    ("utf8_persian_ci", "utf8"),
    ("utf8_esperanto_ci", "utf8"),
    ("utf8_hungarian_ci", "utf8"),
    ("utf8_sinhala_ci", "utf8"),
    ("utf8_german2_ci", "utf8"),
    ("utf8_croatian_ci", "utf8"),
    ("utf8_unicode_520_ci", "utf8"),
    ("utf8_vietnamese_ci", "utf8"),
    ("utf8_general_mysql500_ci", "utf8"),
    ("utf8mb4_unicode_ci", "utf8mb4"),
    ("utf8mb4_icelandic_ci", "utf8mb4"),
    ("utf8mb4_latvian_ci", "utf8mb4"),
    ("utf8mb4_romanian_ci", "utf8mb4"),
    ("utf8mb4_slovenian_ci", "utf8mb4"),
    ("utf8mb4_polish_ci", "utf8mb4"),
    ("utf8mb4_estonian_ci", "utf8mb4"),
    ("utf8mb4_spanish_ci", "utf8mb4"),
    ("utf8mb4_swedish_ci", "utf8mb4"),
    ("utf8mb4_turkish_ci", "utf8mb4"),
    ("utf8mb4_czech_ci", "utf8mb4"),
    ("utf8mb4_danish_ci", "utf8mb4"),
    ("utf8mb4_lithuanian_ci", "utf8mb4"),
    ("utf8mb4_slovak_ci", "utf8mb4"),
    ("utf8mb4_spanish2_ci", "utf8mb4"),
    ("utf8mb4_roman_ci", "utf8mb4"),
    ("utf8mb4_persian_ci", "utf8mb4"),
    ("utf8mb4_esperanto_ci", "utf8mb4"),
    ("utf8mb4_hungarian_ci", "utf8mb4"),
    ("utf8mb4_sinhala_ci", "utf8mb4"),
    ("utf8mb4_german2_ci", "utf8mb4"),
    ("utf8mb4_croatian_ci", "utf8mb4"),
    ("utf8mb4_unicode_520_ci", "utf8mb4"),
    ("utf8mb4_vietnamese_ci", "utf8mb4"),
    ("gb18030_chinese_ci", "gb18030"),
    ("gb18030_bin", "gb18030"),
    ("gb18030_unicode_520_ci", "gb18030"),
    ("utf8mb4_0900_ai_ci", "utf8mb4"),
    ("utf8mb4_de_pb_0900_ai_ci", "utf8mb4"),
    ("utf8mb4_is_0900_ai_ci", "utf8mb4"),
    ("utf8mb4_lv_0900_ai_ci", "utf8mb4"),
    ("utf8mb4_ro_0900_ai_ci", "utf8mb4"),
    ("utf8mb4_sl_0900_ai_ci", "utf8mb4"),
    ("utf8mb4_pl_0900_ai_ci", "utf8mb4"),
    ("utf8mb4_et_0900_ai_ci", "utf8mb4"),
    ("utf8mb4_es_0900_ai_ci", "utf8mb4"),
    ("utf8mb4_sv_0900_ai_ci", "utf8mb4"),
    ("utf8mb4_tr_0900_ai_ci", "utf8mb4"),
    ("utf8mb4_cs_0900_ai_ci", "utf8mb4"),
    ("utf8mb4_da_0900_ai_ci", "utf8mb4"),
    ("utf8mb4_lt_0900_ai_ci", "utf8mb4"),
    ("utf8mb4_sk_0900_ai_ci", "utf8mb4"),
    ("utf8mb4_es_trad_0900_ai_ci", "utf8mb4"),
    ("utf8mb4_la_0900_ai_ci", "utf8mb4"),
    ("utf8mb4_eo_0900_ai_ci", "utf8mb4"),
    ("utf8mb4_hu_0900_ai_ci", "utf8mb4"),
    ("utf8mb4_hr_0900_ai_ci", "utf8mb4"),
    ("utf8mb4_vi_0900_ai_ci", "utf8mb4"),
    ("utf8mb4_0900_as_cs", "utf8mb4"),
    ("utf8mb4_de_pb_0900_as_cs", "utf8mb4"),
    ("utf8mb4_is_0900_as_cs", "utf8mb4"),
    ("utf8mb4_lv_0900_as_cs", "utf8mb4"),
    ("utf8mb4_ro_0900_as_cs", "utf8mb4"),
    ("utf8mb4_sl_0900_as_cs", "utf8mb4"),
    ("utf8mb4_pl_0900_as_cs", "utf8mb4"),
    ("utf8mb4_et_0900_as_cs", "utf8mb4"),
    ("utf8mb4_es_0900_as_cs", "utf8mb4"),
    ("utf8mb4_sv_0900_as_cs", "utf8mb4"),
    ("utf8mb4_tr_0900_as_cs", "utf8mb4"),
    ("utf8mb4_cs_0900_as_cs", "utf8mb4"),
    ("utf8mb4_da_0900_as_cs", "utf8mb4"),
    ("utf8mb4_lt_0900_as_cs", "utf8mb4"),
    ("utf8mb4_sk_0900_as_cs", "utf8mb4"),
    ("utf8mb4_es_trad_0900_as_cs", "utf8mb4"),
    ("utf8mb4_la_0900_as_cs", "utf8mb4"),
    ("utf8mb4_eo_0900_as_cs", "utf8mb4"),
    ("utf8mb4_hu_0900_as_cs", "utf8mb4"),
    ("utf8mb4_hr_0900_as_cs", "utf8mb4"),
    ("utf8mb4_vi_0900_as_cs", "utf8mb4"),
    ("utf8mb4_ja_0900_as_cs", "utf8mb4"),
    ("utf8mb4_ja_0900_as_cs_ks", "utf8mb4"),
    ("utf8mb4_0900_as_ci", "utf8mb4"),
    ("utf8mb4_ru_0900_ai_ci", "utf8mb4"),
    ("utf8mb4_ru_0900_as_cs", "utf8mb4"),
    ("utf8mb4_zh_0900_as_cs", "utf8mb4"),
    ("utf8mb4_0900_bin", "utf8mb4"),
    ("utf8mb4_zh_pinyin_tidb_as_cs", "utf8mb4"),
];

/// Names of SQL modes and their bits.
pub(crate) static SQL_MODES: &[(&str, u64)] = &[
    ("REAL_AS_FLOAT", 1),
    ("PIPES_AS_CONCAT", 2),
    ("ANSI_QUOTES", 4),
    ("IGNORE_SPACE", 8),
    ("NOT_USED", 16),
    ("ONLY_FULL_GROUP_BY", 32),
    ("NO_UNSIGNED_SUBTRACTION", 64),
    ("NO_DIR_IN_CREATE", 128),
    ("POSTGRESQL", 256),
    ("ORACLE", 512),
    ("MSSQL", 1024),
    ("DB2", 2048),
    ("MAXDB", 4096),
    ("NO_KEY_OPTIONS", 8192),
    ("NO_TABLE_OPTIONS", 16384),
    ("NO_FIELD_OPTIONS", 32768),
    ("MYSQL323", 65536),
    ("MYSQL40", 131072),
    ("ANSI", 262144),
    ("NO_AUTO_VALUE_ON_ZERO", 524288),
    ("NO_BACKSLASH_ESCAPES", 1048576),
    ("STRICT_TRANS_TABLES", 2097152),
    ("STRICT_ALL_TABLES", 4194304),
    ("NO_ZERO_IN_DATE", 8388608),
    ("NO_ZERO_DATE", 16777216),
    ("INVALID_DATES", 33554432),
    ("ERROR_FOR_DIVISION_BY_ZERO", 67108864),
    ("TRADITIONAL", 134217728),
    ("NO_AUTO_CREATE_USER", 268435456),
    ("HIGH_NOT_PRECEDENCE", 536870912),
    ("NO_ENGINE_SUBSTITUTION", 1073741824),
    ("PAD_CHAR_TO_FULL_LENGTH", 2147483648),
    ("ALLOW_INVALID_DATES", 4294967296),
];

/// Operators: how Restore writes them, whether they are words.
pub(crate) static OPS: &[(u8, &str, &str, bool)] = &[
    (1, "and", "AND", true),
    (2, "leftshift", "<<", false),
    (3, "rightshift", ">>", false),
    (4, "or", "OR", true),
    (5, "ge", ">=", false),
    (6, "le", "<=", false),
    (7, "eq", "=", false),
    (8, "ne", "!=", false),
    (9, "lt", "<", false),
    (10, "gt", ">", false),
    (11, "plus", "+", false),
    (12, "minus", "-", false),
    (13, "bitand", "&", false),
    (14, "bitor", "|", false),
    (15, "mod", "%", false),
    (16, "bitxor", "^", false),
    (17, "div", "/", false),
    (18, "mul", "*", false),
    (19, "not", "not ", true),
    (20, "!", "!", false),
    (21, "bitneg", "~", false),
    (22, "intdiv", "DIV", true),
    (23, "xor", "XOR", true),
    (24, "nulleq", "<=>", false),
    (25, "in", "IN", true),
    (26, "like", "LIKE", true),
    (27, "case", "CASE", true),
    (28, "regexp", "REGEXP", true),
    (29, "isnull", "IS NULL", true),
    (30, "istrue", "IS TRUE", true),
    (31, "isfalse", "IS FALSE", true),
];

/// The SQL mode of a new parser.
pub const MODE_DEFAULT: u64 = 1436549152;

/// Privileges: number and name.
pub(crate) static PRIVILEGES: &[(i64, &str)] = &[
    (2, "Create"),
    (4, "Select"),
    (8, "Insert"),
    (16, "Update"),
    (32, "Delete"),
    (64, "Show Databases"),
    (128, "Super"),
    (256, "Create User"),
    (1073741824, "Create Tablespace"),
    (512, "Trigger"),
    (1024, "Drop"),
    (2048, "Process"),
    (4096, "Grant Option"),
    (8192, "References"),
    (16384, "Alter"),
    (32768, "Execute"),
    (65536, "Index"),
    (131072, "Create View"),
    (262144, "Show View"),
    (8589934592, "Operate View"),
    (524288, "Create Role"),
    (1048576, "Drop Role"),
    (2097152, "CREATE TEMPORARY TABLES"),
    (4194304, "LOCK TABLES"),
    (8388608, "CREATE ROUTINE"),
    (16777216, "ALTER ROUTINE"),
    (33554432, "EVENT"),
    (67108864, "SHUTDOWN"),
    (134217728, "RELOAD"),
    (268435456, "FILE"),
    (536870912, "CONFIG"),
    (1, "USAGE"),
    (2147483648, "REPLICATION CLIENT"),
    (4294967296, "REPLICATION SLAVE"),
    (17179869184, "ALL PRIVILEGES"),
];
