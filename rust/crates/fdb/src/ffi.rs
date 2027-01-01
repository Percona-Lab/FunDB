//! What is used of fdb_c.h, for API version 900.

use std::ffi::{c_char, c_int, c_void};

#[repr(C)]
pub struct FdbFuture([u8; 0]);
#[repr(C)]
pub struct FdbDatabase([u8; 0]);
#[repr(C)]
pub struct FdbTransaction([u8; 0]);

/// FDBKey. The structures are packed to 4 bytes.
#[repr(C, packed(4))]
#[derive(Clone, Copy)]
pub struct RawKey {
    pub key: *const u8,
    pub key_length: c_int,
}

/// FDBKeyValue.
#[repr(C, packed(4))]
#[derive(Clone, Copy)]
pub struct RawKeyValue {
    pub key: *const u8,
    pub key_length: c_int,
    pub value: *const u8,
    pub value_length: c_int,
}

const _: () = assert!(size_of::<RawKey>() == 12 && size_of::<RawKeyValue>() == 24);

pub const API_VERSION: c_int = 900;

pub const NET_CALLBACKS_ON_EXTERNAL_THREADS: c_int = 61;
pub const NET_EXTERNAL_CLIENT_LIBRARY: c_int = 62;
pub const NET_DISABLE_LOCAL_CLIENT: c_int = 64;
pub const NET_CLIENT_THREADS_PER_VERSION: c_int = 65;

pub const NET_CLIENT_BUGGIFY_ENABLE: c_int = 80;
pub const NET_CLIENT_BUGGIFY_SECTION_ACTIVATED_PROBABILITY: c_int = 82;
pub const NET_CLIENT_BUGGIFY_SECTION_FIRED_PROBABILITY: c_int = 83;

pub const DB_TRANSACTION_TIMEOUT: c_int = 500;

pub const TR_NEXT_WRITE_NO_WRITE_CONFLICT_RANGE: c_int = 30;
pub const TR_READ_YOUR_WRITES_DISABLE: c_int = 51;
pub const TR_PRIORITY_BATCH: c_int = 201;

pub const MUTATION_ADD: c_int = 2;
pub const MUTATION_MAX: c_int = 12;
pub const MUTATION_SET_VERSIONSTAMPED_KEY: c_int = 14;
pub const MUTATION_SET_VERSIONSTAMPED_VALUE: c_int = 15;
pub const MUTATION_COMPARE_AND_CLEAR: c_int = 20;

pub const CONFLICT_READ: c_int = 0;
pub const CONFLICT_WRITE: c_int = 1;

pub const PREDICATE_RETRYABLE: c_int = 50000;
pub const PREDICATE_MAYBE_COMMITTED: c_int = 50001;

pub type Callback = unsafe extern "C" fn(*mut FdbFuture, *mut c_void);

unsafe extern "C" {
    pub fn fdb_get_error(code: c_int) -> *const c_char;
    pub fn fdb_error_predicate(test: c_int, code: c_int) -> c_int;
    pub fn fdb_select_api_version_impl(version: c_int, header: c_int) -> c_int;
    pub fn fdb_network_set_option(option: c_int, value: *const u8, length: c_int) -> c_int;
    pub fn fdb_setup_network() -> c_int;
    pub fn fdb_run_network() -> c_int;
    pub fn fdb_stop_network() -> c_int;

    pub fn fdb_future_destroy(f: *mut FdbFuture);
    pub fn fdb_future_is_ready(f: *mut FdbFuture) -> c_int;
    pub fn fdb_future_set_callback(
        f: *mut FdbFuture,
        callback: Callback,
        parameter: *mut c_void,
    ) -> c_int;
    pub fn fdb_future_get_error(f: *mut FdbFuture) -> c_int;
    pub fn fdb_future_get_int64(f: *mut FdbFuture, out: *mut i64) -> c_int;
    pub fn fdb_future_get_value(
        f: *mut FdbFuture,
        present: *mut c_int,
        value: *mut *const u8,
        length: *mut c_int,
    ) -> c_int;
    pub fn fdb_future_get_keyvalue_array(
        f: *mut FdbFuture,
        out: *mut *const RawKeyValue,
        count: *mut c_int,
        more: *mut c_int,
    ) -> c_int;
    pub fn fdb_future_get_key_array(
        f: *mut FdbFuture,
        out: *mut *const RawKey,
        count: *mut c_int,
    ) -> c_int;

    pub fn fdb_create_database(path: *const c_char, out: *mut *mut FdbDatabase) -> c_int;
    pub fn fdb_create_database_from_connection_string(
        s: *const c_char,
        out: *mut *mut FdbDatabase,
    ) -> c_int;
    pub fn fdb_database_destroy(d: *mut FdbDatabase);
    pub fn fdb_database_set_option(
        d: *mut FdbDatabase,
        option: c_int,
        value: *const u8,
        length: c_int,
    ) -> c_int;
    pub fn fdb_database_create_transaction(
        d: *mut FdbDatabase,
        out: *mut *mut FdbTransaction,
    ) -> c_int;

    pub fn fdb_transaction_destroy(t: *mut FdbTransaction);
    pub fn fdb_transaction_set_option(
        t: *mut FdbTransaction,
        option: c_int,
        value: *const u8,
        length: c_int,
    ) -> c_int;
    pub fn fdb_transaction_set_read_version(t: *mut FdbTransaction, version: i64);
    pub fn fdb_transaction_get_read_version(t: *mut FdbTransaction) -> *mut FdbFuture;
    pub fn fdb_transaction_get(
        t: *mut FdbTransaction,
        key: *const u8,
        length: c_int,
        snapshot: c_int,
    ) -> *mut FdbFuture;
    pub fn fdb_transaction_get_range(
        t: *mut FdbTransaction,
        begin: *const u8,
        begin_length: c_int,
        begin_or_equal: c_int,
        begin_offset: c_int,
        end: *const u8,
        end_length: c_int,
        end_or_equal: c_int,
        end_offset: c_int,
        limit: c_int,
        target_bytes: c_int,
        mode: c_int,
        iteration: c_int,
        snapshot: c_int,
        reverse: c_int,
    ) -> *mut FdbFuture;
    pub fn fdb_transaction_set(
        t: *mut FdbTransaction,
        key: *const u8,
        key_length: c_int,
        value: *const u8,
        value_length: c_int,
    );
    pub fn fdb_transaction_atomic_op(
        t: *mut FdbTransaction,
        key: *const u8,
        key_length: c_int,
        value: *const u8,
        value_length: c_int,
        operation: c_int,
    );
    pub fn fdb_transaction_clear(t: *mut FdbTransaction, key: *const u8, length: c_int);
    pub fn fdb_transaction_clear_range(
        t: *mut FdbTransaction,
        begin: *const u8,
        begin_length: c_int,
        end: *const u8,
        end_length: c_int,
    );
    pub fn fdb_transaction_watch(
        t: *mut FdbTransaction,
        key: *const u8,
        length: c_int,
    ) -> *mut FdbFuture;
    pub fn fdb_transaction_commit(t: *mut FdbTransaction) -> *mut FdbFuture;
    pub fn fdb_transaction_get_committed_version(t: *mut FdbTransaction, out: *mut i64) -> c_int;
    pub fn fdb_transaction_on_error(t: *mut FdbTransaction, code: c_int) -> *mut FdbFuture;
    pub fn fdb_transaction_add_conflict_range(
        t: *mut FdbTransaction,
        begin: *const u8,
        begin_length: c_int,
        end: *const u8,
        end_length: c_int,
        kind: c_int,
    ) -> c_int;
    pub fn fdb_transaction_get_estimated_range_size_bytes(
        t: *mut FdbTransaction,
        begin: *const u8,
        begin_length: c_int,
        end: *const u8,
        end_length: c_int,
    ) -> *mut FdbFuture;
    pub fn fdb_transaction_get_range_split_points(
        t: *mut FdbTransaction,
        begin: *const u8,
        begin_length: c_int,
        end: *const u8,
        end_length: c_int,
        chunk_size: i64,
    ) -> *mut FdbFuture;

    pub fn atexit(f: extern "C" fn()) -> c_int;
}

/// The length for C. A slice that is too long for it is cut, still far above what FoundationDB takes,
/// so that it is refused.
pub fn length(b: &[u8]) -> c_int {
    c_int::try_from(b.len()).unwrap_or(c_int::MAX)
}
