// What scripts find in a context besides the language: console, session and
// mysql. server calls the server with the number of an operation.
(function (server, global) {
"use strict";
const LOAD = 0, LOG = 1, EXECUTE = 2, PREPARE = 3, RUN = 4, FORGET = 5, GET = 6, SET = 7, ALLOWED = 8;
const O = Object, S = String, A = Array, J = JSON, E = Error, now = Date.now;
const tagOf = O.prototype.toString, isArray = A.isArray;
const define = (o, name, value) => O.defineProperty(o, name, {value, writable: true, configurable: true, enumerable: false});

// console

const Info = "Info", Warning = "Warning", Failure = "Error", Debug = "Debug";
let groups = [];
let counters = new Map(), timers = new Map();

function detail(v) {
	switch (typeof v) {
	case "string":
		return v;
	case "symbol":
		return v.toString();
	case "function":
		return S(v);
	case "object":
		if (v === null)
			return "null";
		if (v instanceof E)
			return S(v);
		const tag = tagOf.call(v);
		if (tag === "[object Array]" || tag === "[object Date]" || tag === "[object RegExp]")
			return tag;
		if (typeof v.toString === "function" && v.toString !== O.prototype.toString)
			return tag;
		const c = v.constructor;
		return typeof c !== "function" ? tag : "#<" + (c.name || "Object") + ">";
	}
	return S(v);
}

function plain(v) {
	try {
		return typeof v === "symbol" ? v.toString() : S(v);
	} catch (e) {
		return tagOf.call(v);
	}
}

function format(args, show) {
	if (args.length === 0)
		return "";
	let at = 0, text = "";
	if (typeof args[0] === "string" && args.length > 1) {
		const f = args[0];
		at = 1;
		for (let i = 0; i < f.length; i++) {
			const c = f[i], d = f[i + 1];
			if (at >= args.length) { // the rest stays as it is
				text += f.slice(i);
				break;
			}
			if (c === "%" && d === "%") {
				text += "%";
				i++;
			} else if (c === "%" && "sdifoOc".includes(d) && d !== undefined) {
				const v = args[at++];
				i++;
				if (d === "s")
					text += show(v);
				else if (d === "d" || d === "i")
					text += typeof v === "symbol" ? "NaN" : S(parseInt(v, 10));
				else if (d === "f")
					text += typeof v === "symbol" ? "NaN" : S(parseFloat(v));
				else if (d !== "c")
					text += show(v);
			} else {
				text += c;
			}
		}
	}
	for (; at < args.length; at++)
		text += (at > 0 ? " " : "") + show(args[at]);
	return text;
}

function log(level, args, label) {
	server(LOG, level, groups, !!label, format(args, detail), format(args, plain));
}

const labelled = label => label === undefined ? "default" : S(label);

function passed(name) {
	const ms = now() - timers.get(name);
	return name + ": " + ms + "ms";
}

const nothing = () => {};
const console = {
	log(...a) { if (a.length) log(Info, a); },
	info(...a) { if (a.length) log(Info, a); },
	debug(...a) { if (a.length) log(Debug, a); },
	warn(...a) { if (a.length) log(Warning, a); },
	error(...a) { if (a.length) log(Failure, a); },
	assert(ok, ...a) {
		if (ok)
			return;
		if (a.length === 0)
			log(Failure, ["Assertion failed"]);
		else if (typeof a[0] === "string")
			log(Failure, ["Assertion failed: " + a[0], ...a.slice(1)]);
		else
			log(Failure, ["Assertion failed:", ...a]);
	},
	clear() { groups = []; },
	count(label) {
		const name = labelled(label), n = (counters.get(name) || 0) + 1;
		counters.set(name, n);
		log(Info, [name + ": " + n]);
	},
	countReset(label) {
		const name = labelled(label);
		if (counters.has(name))
			counters.set(name, 0);
		else
			log(Warning, [name + ": there is no counter to reset"]);
	},
	group(...a) {
		if (a.length)
			log(Info, a, true);
		groups = [...groups, a.length ? format(a, detail) : null];
	},
	groupCollapsed(...a) { console.group(...a); },
	groupEnd() { groups = groups.slice(0, -1); },
	time(label) {
		const name = labelled(label);
		if (timers.has(name))
			log(Warning, [name + ": timer has been started already"]);
		else
			timers.set(name, now());
	},
	timeLog(label, ...a) {
		const name = labelled(label);
		if (timers.has(name))
			log(Info, [passed(name), ...a]);
		else
			log(Warning, [name + ": no such timer"]);
	},
	timeEnd(label) {
		const name = labelled(label);
		if (timers.has(name)) {
			log(Info, [passed(name)]);
			timers.delete(name);
		} else {
			log(Warning, [name + ": no such timer"]);
		}
	},
	table: nothing, dir: nothing, dirxml: nothing, trace: nothing,
};
define(global, "console", console);

// SQL

const IntegerType = O.freeze({BIGINT: "BIGINT", STRING: "STRING", UNSAFE_BIGINT: "UNSAFE_BIGINT", UNSAFE_STRING: "UNSAFE_STRING"});
const DecimalType = O.freeze({STRING: "STRING", NUMBER: "NUMBER"});

class SqlError extends E {
	constructor(sql_state, message, errno) {
		super(message);
		define(this, "sql_state", S(sql_state));
		define(this, "sqlState", S(sql_state));
		define(this, "errno", errno === undefined ? 1644 : Number(errno));
		define(this, "code", this.errno);
	}
}
define(SqlError.prototype, "name", "SqlError");

// ask calls the server and turns its errors into exceptions.
function ask(...a) {
	const r = server(...a);
	if (r[0] === 0)
		return r[1];
	throw new SqlError(r[2], r[3], r[1]);
}

class Column {
	#c;
	constructor(c) { this.#c = c; }
	getColumnLabel() { return this.#c[0]; }
	getColumnName() { return this.#c[1]; }
	getTableLabel() { return this.#c[2]; }
	getTableName() { return this.#c[3]; }
	getSchemaName() { return this.#c[4]; }
	getType() { return this.#c[5]; }
	getLength() { return this.#c[6]; }
	getFractionalDigits() { return this.#c[7]; }
	getCharacterSetName() { return this.#c[8]; }
	getCollationName() { return this.#c[9]; }
	isNumberSigned() { return this.#c[10]; }
	isPadded() { return this.#c[11]; }
}

class SqlWarning {
	constructor(level, code, message) {
		this.level = level;
		this.code = code;
		this.message = message;
	}
	getLevel() { return this.level; }
	getCode() { return this.code; }
	getMessage() { return this.message; }
}

class Row {
	#values;
	#names;
	constructor(values, names) {
		this.#values = values;
		this.#names = names;
		for (let i = 0; i < values.length; i++) {
			O.defineProperty(this, i, {value: values[i], enumerable: false});
			const n = names[i];
			if (!(n in this))
				O.defineProperty(this, n, {value: values[i], enumerable: true});
		}
	}
	getField(name) {
		const i = this.#names.indexOf(S(name));
		if (i < 0)
			throw new E("Field '" + S(name) + "' does not exist in the row");
		return this.#values[i];
	}
	getLength() { return this.#values.length; }
	get length() { return this.#values.length; }
	toArray() { return this.#values.slice(); }
	toJSON() {
		const o = {};
		for (let i = 0; i < this.#values.length; i++)
			o[this.#names[i]] = this.#values[i];
		return o;
	}
}

class SqlResult {
	#sets;
	#at = 0;
	#next = 0;
	#names;
	#warnings;
	#affected;
	#inserted;
	#time;
	constructor(r) {
		[this.#affected, this.#inserted, this.#time, this.#warnings, this.#sets] = r;
		this.#read();
	}
	#read() {
		const set = this.#sets[this.#at];
		this.#names = set ? set[0].map(c => c[0]) : [];
		this.#next = 0;
	}
	hasData() { return this.#at < this.#sets.length; }
	fetchOne() {
		const set = this.#sets[this.#at];
		if (!set || this.#next >= set[1].length)
			return null;
		const row = new Row(set[1][this.#next], this.#names);
		set[1][this.#next++] = undefined;
		return row;
	}
	fetchAll() {
		const rows = [];
		for (let r; (r = this.fetchOne()) !== null;)
			rows.push(r);
		return rows;
	}
	nextResult() {
		if (this.#at + 1 >= this.#sets.length) {
			this.#at = this.#sets.length;
			return false;
		}
		this.#at++;
		this.#read();
		return true;
	}
	close() { this.#sets = []; }
	getColumnCount() { return this.#names.length; }
	getColumnNames() { return this.#names.slice(); }
	getColumns() {
		const set = this.#sets[this.#at];
		return set ? set[0].map(c => new Column(c)) : [];
	}
	getAffectedItemsCount() { return this.#affected; }
	getAffectedRowsCount() { return this.#affected; }
	getAutoIncrementValue() { return this.#inserted; }
	getExecutionTime() { return this.#time; }
	getWarningsCount() { return this.#warnings.length; }
	getWarnings() { return this.#warnings.map(w => new SqlWarning(...w)); }
}

const defaults = {passResultToClient: false, charsetName: "utf8mb4", integerType: "UNSAFE_STRING", decimalType: "STRING"};
let options = {};

function checkOptions(o) {
	if (typeof o === "string")
		o = J.parse(o);
	if (o === undefined || o === null)
		return {};
	if (typeof o !== "object")
		throw new TypeError("Options have to be an object");
	const r = {};
	for (const k of O.keys(o)) {
		if (!(k in defaults))
			throw new E("Unknown option '" + k + "'");
		r[k] = typeof o[k] === "string" ? o[k].replace(/^mysql\.(IntegerType|DecimalType)\./, "") : o[k];
	}
	if (r.integerType !== undefined && !(r.integerType in IntegerType))
		throw new E("Invalid value for option 'integerType'");
	if (r.decimalType !== undefined && !(r.decimalType in DecimalType))
		throw new E("Invalid value for option 'decimalType'");
	if (r.charsetName !== undefined && !/^utf8(mb4)?$/i.test(r.charsetName))
		throw new E("Unsupported character set '" + r.charsetName + "'");
	return r;
}

const how = o => [!!o.passResultToClient, o.integerType || "", o.decimalType || ""];

class SqlExecute {
	#sql;
	#options;
	constructor(sql, o) {
		this.#sql = S(sql);
		this.#options = {...options, ...checkOptions(o)};
	}
	execute() { return new SqlResult(ask(EXECUTE, this.#sql, ...how(this.#options))); }
	getSql() { return this.#sql; }
}

// param is how a value gets into a statement.
function param(v) {
	if (v instanceof Date)
		return v.toISOString().slice(0, -1).replace("T", " ");
	if (v instanceof Set)
		return [...v].join(",");
	if (typeof v === "object" && v !== null && !(v instanceof ArrayBuffer) && !ArrayBuffer.isView(v))
		return J.stringify(v);
	return v;
}

class PreparedStatement {
	#id;
	#options;
	#bound = [];
	#count;
	constructor(sql, o) {
		this.#options = {...options, ...checkOptions(o)};
		[this.#id, this.#count] = ask(PREPARE, S(sql));
	}
	#check() {
		if (this.#id === null)
			throw new E("The prepared statement has been deallocated");
	}
	bind(...values) {
		this.#check();
		this.#bound = this.#bound.concat(...values);
		return this;
	}
	execute(...values) {
		this.#check();
		const bound = this.#bound.concat(...values);
		this.#bound = [];
		return new SqlResult(ask(RUN, this.#id, bound.map(param), ...how(this.#options)));
	}
	getOption(name) { return {...defaults, ...this.#options}[name]; }
	setOptions(o) { O.assign(this.#options, checkOptions(o)); }
	deallocate() {
		if (this.#id !== null)
			ask(FORGET, this.#id);
		this.#id = null;
	}
}

const run = (sql, values) => values === undefined ? new SqlExecute(sql).execute() : (() => {
	const p = new PreparedStatement(sql);
	try {
		return p.execute(values);
	} finally {
		p.deallocate();
	}
})();
const some = r => r.fetchOne() !== null;
const quoteName = name => "`" + S(name).replaceAll("`", "``") + "`";

class Argument {
	constructor(v) { this.val = v === undefined ? null : v; }
}

class Table {
	#schema;
	#name;
	constructor(schema, name) { this.#schema = schema; this.#name = S(name); }
	getName() { return this.#name; }
	getSchema() { return this.#schema; }
	getSession() { return session; }
	existsInDatabase() {
		return some(run("SELECT 1 FROM information_schema.TABLES WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?", [this.#schema.getName(), this.#name]));
	}
	count() { return run("SELECT COUNT(*) FROM " + quoteName(this.#schema.getName()) + "." + quoteName(this.#name)).fetchOne()[0]; }
	isView() {
		const r = run("SELECT TABLE_TYPE FROM information_schema.TABLES WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?", [this.#schema.getName(), this.#name]).fetchOne();
		return r !== null && r[0].includes("VIEW");
	}
}

function routine(schema, name, kind) {
	const full = quoteName(schema) + "." + quoteName(name);
	if (!some(run("SELECT 1 FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA = ? AND ROUTINE_NAME = ? AND ROUTINE_TYPE = ?", [schema, S(name), kind])))
		throw new SqlError("42000", kind + " " + S(schema) + "." + S(name) + " does not exist", 1305);
	let closed = false;
	const open = () => {
		if (closed)
			throw new E("The routine has been closed");
	};
	const f = kind === "FUNCTION" ? (...a) => {
		open();
		return run("SELECT " + full + "(" + a.map(() => "?").join(", ") + ")", a).fetchOne()[0];
	} : (...a) => {
		open();
		const values = [], outs = [];
		const list = a.map((v, i) => {
			if (!(v instanceof Argument)) {
				values.push(v);
				return "?";
			}
			const n = "fundb js " + i;
			ask(SET, n, param(v.val));
			outs.push([n, v]);
			return "@`" + n + "`";
		});
		const r = run("CALL " + full + "(" + list.join(", ") + ")", values);
		for (const [n, v] of outs) {
			v.val = ask(GET, n);
			ask(SET, n, null);
		}
		return r;
	};
	define(f, "close", () => { closed = true; });
	return f;
}

class Schema {
	#name;
	constructor(name) { this.#name = S(name); }
	getName() { return this.#name; }
	getSession() { return session; }
	existsInDatabase() { return some(run("SELECT 1 FROM information_schema.SCHEMATA WHERE SCHEMA_NAME = ?", [this.#name])); }
	getTable(name) { return new Table(this, name); }
	getTables() {
		return run("SELECT TABLE_NAME FROM information_schema.TABLES WHERE TABLE_SCHEMA = ? ORDER BY TABLE_NAME", [this.#name]).fetchAll().map(r => new Table(this, r[0]));
	}
	getFunction(name) { return routine(this.#name, name, "FUNCTION"); }
	getProcedure(name) { return routine(this.#name, name, "PROCEDURE"); }
}

let savepoints = 0;
const api = {
	sql(sql, o) { return new SqlExecute(sql, o); },
	runSql(sql, a, o) {
		if (a !== undefined && a !== null && !isArray(a)) {
			o = a;
			a = undefined;
		}
		if (a === undefined || a === null)
			return new SqlExecute(sql, o).execute();
		const p = new PreparedStatement(sql, o);
		try {
			return p.execute(a);
		} finally {
			p.deallocate();
		}
	},
	prepare(sql, o) { return new PreparedStatement(sql, o); },
	setOptions(o) { options = {...options, ...checkOptions(o)}; },
	getOption(name) {
		if (!(name in defaults))
			throw new E("Unknown option '" + S(name) + "'");
		return {...defaults, ...options}[name];
	},
	quoteName(name) { return quoteName(name); },
	getSchema(name) { return new Schema(name); },
	getDefaultSchema() {
		const r = run("SELECT DATABASE()").fetchOne();
		return r[0] === null ? null : new Schema(r[0]);
	},
	getSchemas() { return run("SELECT SCHEMA_NAME FROM information_schema.SCHEMATA ORDER BY SCHEMA_NAME").fetchAll().map(r => new Schema(r[0])); },
	createSchema(name) {
		run("CREATE DATABASE " + quoteName(name));
		return new Schema(name);
	},
	dropSchema(name) { run("DROP DATABASE IF EXISTS " + quoteName(name)); },
	startTransaction() { run("START TRANSACTION"); },
	commit() { run("COMMIT"); },
	rollback() { run("ROLLBACK"); },
	autocommit(on) { run("SET autocommit = " + (on ? 1 : 0)); },
	setSavepoint(name) {
		if (name === undefined)
			name = "TXSP" + ++savepoints;
		run("SAVEPOINT " + quoteName(name));
		return S(name);
	},
	rollbackTo(name) { run("ROLLBACK TO SAVEPOINT " + quoteName(name)); },
	releaseSavepoint(name) { run("RELEASE SAVEPOINT " + quoteName(name)); },
};
for (const k of O.keys(api))
	define(api, k, api[k]);
O.defineProperty(api, "options", {get: () => ({...defaults, ...options}), configurable: true});

// Everything else in session is a user variable.
const session = new Proxy(api, {
	get(o, name) { return typeof name === "symbol" || name in o ? o[name] : ask(GET, name); },
	set(o, name, value) {
		if (typeof name === "symbol" || name in o)
			return false;
		ask(SET, name, param(value));
		return true;
	},
	has(o, name) { return typeof name === "symbol" || name in o || ask(GET, name) !== null; },
	deleteProperty(o, name) {
		if (typeof name !== "symbol" && !(name in o))
			ask(SET, name, null);
		return true;
	},
});

const mysql = {
	getSession: () => session,
	arg: v => new Argument(v),
	rand: () => Math.random(),
	sleep: s => { run("SELECT SLEEP(?)", [s]); },
	uuid: () => run("SELECT UUID()").fetchOne()[0],
	isUUID: v => run("SELECT IS_UUID(?)", [v]).fetchOne()[0] === 1,
	SqlError, SQLError: SqlError, IntegerType, DecimalType,
};

// They exist only where scripts may use SQL.
for (const [name, value] of [["session", session], ["mysql", mysql]]) {
	O.defineProperty(global, name, {
		configurable: true, enumerable: false,
		get() {
			server(ALLOWED, name);
			return value;
		},
		set(v) { define(global, name, v); },
	});
}

const text = v => {
	try {
		return S(v);
	} catch (e) {
		return tagOf.call(v);
	}
};

return [
	// describe tells about an exception: its text, the stack, and for errors
	// of SQL their number, state and message.
	e => {
		if (!(e instanceof E))
			return [text(e), null, null, null, null];
		if (e.name === "InternalError" && e.message === "out of memory")
			return ["Memory limit exceeded.", null, null, null, null];
		const stack = typeof e.stack === "string" ? e.stack : "";
		return e instanceof SqlError ? [text(e), stack, e.errno, e.sql_state, S(e.message)] : [text(e), stack, null, null, null];
	},
	// convert turns an object into a kind and a value.
	v => {
		if (typeof v === "symbol")
			return ["symbol", v.toString()];
		if (v instanceof Date)
			return ["date", v.getTime(), text(v)];
		if (v instanceof Set)
			return ["set", [...v].map(S).join(",")];
		if (v instanceof ArrayBuffer || ArrayBuffer.isView(v))
			return [v instanceof Float32Array ? "vector" : "bytes", v, text(v)];
		return ["object", text(v)];
	},
	// toJSON does so for a column of type JSON.
	v => {
		switch (typeof v) {
		case "undefined":
			return null;
		case "string":
			return ["json", v];
		case "object":
			return v === null ? null : ["json", J.stringify(v)];
		}
		return ["scalar", text(v)];
	},
];
})
