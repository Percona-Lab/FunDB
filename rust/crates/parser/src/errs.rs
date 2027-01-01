// Made by rust/reference/parser/gen from TiDB's parser (Apache-2.0). Do not change by hand.

#![allow(dead_code)]

use crate::base::ErrorKind;

pub(crate) static ERR_WARN_OPTIMIZER_HINT_UNSUPPORTED_HINT: ErrorKind = ErrorKind {
    class: "parser",
    code: 8061,
    message: "Optimizer hint %s is not supported by TiDB and is ignored",
};
pub(crate) static ERR_WARN_OPTIMIZER_HINT_INVALID_TOKEN: ErrorKind = ErrorKind {
    class: "parser",
    code: 8062,
    message: "Cannot use %s '%s' (tok = %d) in an optimizer hint",
};
pub(crate) static ERR_WARN_MEMORY_QUOTA_OVERFLOW: ErrorKind = ErrorKind {
    class: "parser",
    code: 8063,
    message: "Max value of MEMORY_QUOTA is %d bytes, ignore this invalid limit",
};
pub(crate) static ERR_WARN_OPTIMIZER_HINT_PARSE_ERROR: ErrorKind = ErrorKind {
    class: "parser",
    code: 8064,
    message: "Optimizer hint syntax error at %v",
};
pub(crate) static ERR_WARN_OPTIMIZER_HINT_INVALID_INTEGER: ErrorKind = ErrorKind {
    class: "parser",
    code: 8065,
    message: "integer value is out of range in '%s'",
};
pub(crate) static ERR_WARN_OPTIMIZER_HINT_WRONG_POS: ErrorKind = ErrorKind {
    class: "parser",
    code: 8066,
    message: "Optimizer hint can only be followed by certain keywords like SELECT, INSERT, etc.",
};
pub(crate) static ERR_SYNTAX: ErrorKind = ErrorKind {
    class: "parser",
    code: 1149,
    message: "You have an error in your SQL syntax; check the manual that corresponds to your MySQL server version for the right syntax to use",
};
pub(crate) static ERR_PARSE: ErrorKind = ErrorKind {
    class: "parser",
    code: 1064,
    message: "%s %s",
};
pub(crate) static ERR_UNKNOWN_CHARACTER_SET: ErrorKind = ErrorKind {
    class: "parser",
    code: 1115,
    message: "Unknown character set: '%-.64s'",
};
pub(crate) static ERR_INVALID_YEAR_COLUMN_LENGTH: ErrorKind = ErrorKind {
    class: "parser",
    code: 1818,
    message: "Supports only YEAR or YEAR(4) column",
};
pub(crate) static ERR_WRONG_ARGUMENTS: ErrorKind = ErrorKind {
    class: "parser",
    code: 1210,
    message: "Incorrect arguments to %s",
};
pub(crate) static ERR_WRONG_FIELD_TERMINATORS: ErrorKind = ErrorKind {
    class: "parser",
    code: 1083,
    message: "Field separator argument is not what is expected; check the manual",
};
pub(crate) static ERR_TOO_BIG_DISPLAY_WIDTH: ErrorKind = ErrorKind {
    class: "parser",
    code: 1439,
    message: "Display width out of range for column '%-.192s' (max = %d)",
};
pub(crate) static ERR_TOO_BIG_PRECISION: ErrorKind = ErrorKind {
    class: "parser",
    code: 1426,
    message: "Too-big precision %d specified for '%-.192s'. Maximum is %d.",
};
pub(crate) static ERR_UNKNOWN_ALTER_LOCK: ErrorKind = ErrorKind {
    class: "parser",
    code: 1801,
    message: "Unknown LOCK type '%s'",
};
pub(crate) static ERR_UNKNOWN_ALTER_ALGORITHM: ErrorKind = ErrorKind {
    class: "parser",
    code: 1800,
    message: "Unknown ALGORITHM '%s'",
};
pub(crate) static ERR_WRONG_VALUE: ErrorKind = ErrorKind {
    class: "parser",
    code: 1525,
    message: "Incorrect %-.32s value: '%-.128s'",
};
pub(crate) static ERR_WARN_DEPRECATED_SYNTAX: ErrorKind = ErrorKind {
    class: "parser",
    code: 1287,
    message: "'%s' is deprecated and will be removed in a future release. Please use %s instead",
};
pub(crate) static ERR_WARN_DEPRECATED_SYNTAX_NO_REPLACEMENT: ErrorKind = ErrorKind {
    class: "parser",
    code: 1681,
    message: "%s is deprecated and will be removed in a future release.%s",
};
pub(crate) static ERR_WRONG_USAGE: ErrorKind = ErrorKind {
    class: "parser",
    code: 1221,
    message: "Incorrect usage of %s and %s",
};
pub(crate) static ERR_WRONG_DB_NAME: ErrorKind = ErrorKind {
    class: "parser",
    code: 1102,
    message: "Incorrect database name '%-.100s'",
};
pub(crate) static ERR_DATA_OUT_OF_RANGE: ErrorKind = ErrorKind {
    class: "parser",
    code: 1690,
    message: "%s value is out of range in '%s'",
};
pub(crate) static AST_ERR_NO_PARTS: ErrorKind = ErrorKind {
    class: "ddl",
    code: 1504,
    message: "Number of %-.64s = 0 is not an allowed value",
};
pub(crate) static AST_ERR_PARTITION_COLUMN_LIST: ErrorKind = ErrorKind {
    class: "ddl",
    code: 1653,
    message: "Inconsistency in usage of column lists for partitioning",
};
pub(crate) static AST_ERR_PARTITION_REQUIRES_VALUES: ErrorKind = ErrorKind {
    class: "ddl",
    code: 1479,
    message: "Syntax : %-.64s PARTITIONING requires definition of VALUES %-.64s for each partition",
};
pub(crate) static AST_ERR_PARTITIONS_MUST_BE_DEFINED: ErrorKind = ErrorKind {
    class: "ddl",
    code: 1492,
    message: "For %-.64s partitions each partition must be defined",
};
pub(crate) static AST_ERR_PARTITION_WRONG_NO_PART: ErrorKind = ErrorKind {
    class: "ddl",
    code: 1484,
    message: "Wrong number of partitions defined, mismatch with previous setting",
};
pub(crate) static AST_ERR_PARTITION_WRONG_NO_SUBPART: ErrorKind = ErrorKind {
    class: "ddl",
    code: 1485,
    message: "Wrong number of subpartitions defined, mismatch with previous setting",
};
pub(crate) static AST_ERR_PARTITION_WRONG_VALUES: ErrorKind = ErrorKind {
    class: "ddl",
    code: 1480,
    message: "Only %-.64s PARTITIONING can use VALUES %-.64s in partition definition",
};
pub(crate) static AST_ERR_ROW_SINGLE_PARTITION_FIELD: ErrorKind = ErrorKind {
    class: "ddl",
    code: 1658,
    message: "Row expressions in VALUES IN only allowed for multi-field column partitioning",
};
pub(crate) static AST_ERR_SUBPARTITION: ErrorKind = ErrorKind {
    class: "ddl",
    code: 1500,
    message: "It is only possible to mix RANGE/LIST partitioning with HASH/KEY partitioning for subpartitioning",
};
pub(crate) static AST_ERR_SYSTEM_VERSIONING_WRONG_PARTITIONS: ErrorKind = ErrorKind {
    class: "ddl",
    code: 4128,
    message: "Wrong Partitions: must have at least one HISTORY and exactly one last CURRENT",
};
pub(crate) static AST_ERR_TOO_MANY_VALUES: ErrorKind = ErrorKind {
    class: "ddl",
    code: 1657,
    message: "Cannot have more than one value for this type of %-.64s partitioning",
};
pub(crate) static AST_ERR_WRONG_PARTITION_TYPE_EXPECTED_SYSTEM_TIME: ErrorKind = ErrorKind {
    class: "ddl",
    code: 4113,
    message: "Wrong partitioning type, expected type: `SYSTEM_TIME`",
};
pub(crate) static AST_ERR_UNKNOWN_CHARACTER_SET: ErrorKind = ErrorKind {
    class: "ddl",
    code: 1115,
    message: "Unknown character set: '%-.64s'",
};
pub(crate) static AST_ERR_COALESCE_PARTITION_NO_PARTITION: ErrorKind = ErrorKind {
    class: "ddl",
    code: 1515,
    message: "At least one partition must be coalesced",
};
pub(crate) static AST_ERR_WRONG_USAGE: ErrorKind = ErrorKind {
    class: "ddl",
    code: 1221,
    message: "Incorrect usage of %s and %s",
};
pub(crate) static ERR_INVALID_DEFAULT: ErrorKind = ErrorKind {
    class: "types",
    code: 1067,
    message: "Invalid default value for '%-.192s'",
};
pub(crate) static ERR_TRUNCATED_WRONG_VALUE: ErrorKind = ErrorKind {
    class: "types",
    code: 1292,
    message: "Truncated incorrect %-.64s value: '%-.128s'",
};
pub(crate) static ERR_ILLEGAL_VALUE_FOR_TYPE: ErrorKind = ErrorKind {
    class: "types",
    code: 1367,
    message: "Illegal %s '%-.192s' value found during parsing",
};
pub(crate) static ERR_UNKNOWN_COLLATION: ErrorKind = ErrorKind {
    class: "ddl",
    code: 1273,
    message: "Unknown collation: '%-.64s'",
};
pub(crate) static ERR_COLLATION_CHARSET_MISMATCH: ErrorKind = ErrorKind {
    class: "ddl",
    code: 1253,
    message: "COLLATION '%s' is not valid for CHARACTER SET '%s'",
};
pub(crate) static ERR_INVALID_CHARACTER_STRING: ErrorKind = ErrorKind {
    class: "parser",
    code: 1300,
    message: "Invalid %s character string: '%.64s'",
};
