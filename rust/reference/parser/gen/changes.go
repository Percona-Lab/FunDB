package main

import (
	"log"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
)

// change is an addition to TiDB's parser: what stands in a file, and what takes its place.
// With until, all from old up to there.
type change struct{ file, old, new, until string }

// changes are what MySQL has and TiDB's grammar does not.
var changes = []change{
	// SELECT ... FROM (SELECT ...) AS t (a, b)
	{"parser.y", `|	"LATERAL" SubSelect TableAsName IdentListWithParenOpt
`, `|	SubSelect TableAsName '(' IdentList ')'
	{
		resultNode := $1.(*ast.SubqueryExpr).Query
		$$ = &ast.TableSource{Source: resultNode, AsName: $2.(ast.CIStr), ColumnNames: $4.([]ast.CIStr)}
	}
|	"LATERAL" SubSelect TableAsName IdentListWithParenOpt
`, ""},
	// SHOW WARNINGS LIMIT 1, and the same for errors
	{"parser.y", `|	"WARNINGS"
	{
		$$ = &ast.ShowStmt{Tp: ast.ShowWarnings}
	}
`, `|	"WARNINGS" SelectStmtLimit
	{
		$$ = &ast.ShowStmt{Tp: ast.ShowWarnings, ShowProfileLimit: $2.(*ast.Limit)}
	}
|	"WARNINGS"
	{
		$$ = &ast.ShowStmt{Tp: ast.ShowWarnings}
	}
`, ""},
	{"parser.y", `|	"ERRORS"
	{
		$$ = &ast.ShowStmt{Tp: ast.ShowErrors}
	}
`, `|	"ERRORS" SelectStmtLimit
	{
		$$ = &ast.ShowStmt{Tp: ast.ShowErrors, ShowProfileLimit: $2.(*ast.Limit)}
	}
|	"ERRORS"
	{
		$$ = &ast.ShowStmt{Tp: ast.ShowErrors}
	}
`, ""},
	// SHOW STORAGE ENGINES, SHOW LOCAL VARIABLES
	{"parser.y", `ShowTargetFilterable:
	"ENGINES"
`, `ShowTargetFilterable:
	"STORAGE" "ENGINES"
	{
		$$ = &ast.ShowStmt{Tp: ast.ShowEngines}
	}
|	"ENGINES"
`, ""},
	{"parser.y", `GlobalScope:
	{
		$$ = false
	}
`, `GlobalScope:
	{
		$$ = false
	}
|	"LOCAL"
	{
		$$ = false
	}
`, ""},
	// BEGIN WORK, COMMIT WORK, ROLLBACK WORK
	{"misc.go", `	"WITHOUT": `, `	"WORK":                           work,
	"WITHOUT": `, ""},
	{"parser.y", `	workload                   "WORKLOAD"
`, `	work                       "WORK"
	workload                   "WORKLOAD"
`, ""},
	{"parser.y", `	PrimaryOpt          "Optional primary keyword"
`, `	PrimaryOpt          "Optional primary keyword"
	WorkOpt             "WORK or empty"
	PrecisionOpt        "PRECISION or empty"
`, ""},
	{"parser.y", `PrimaryOpt:
`, `WorkOpt:
	{}
|	"WORK"

PrecisionOpt:
	{}
|	"PRECISION"

PrimaryOpt:
`, ""},
	{"parser.y", `|	"DUPLICATE"
|	"DYNAMIC"
`, `|	"DUPLICATE"
|	"WORK"
|	"SOUNDS"
|	"DYNAMIC"
`, ""},
	{"parser.y", `BeginTransactionStmt:
	"BEGIN"
`, `BeginTransactionStmt:
	"BEGIN" WorkOpt
`, ""},
	{"parser.y", `CommitStmt:
	"COMMIT"
	{
		$$ = &ast.CommitStmt{}
	}
|	"COMMIT" CompletionTypeWithinTransaction
	{
		$$ = &ast.CommitStmt{CompletionType: $2.(ast.CompletionType)}
	}
`, `CommitStmt:
	"COMMIT" WorkOpt
	{
		$$ = &ast.CommitStmt{}
	}
|	"COMMIT" WorkOpt CompletionTypeWithinTransaction
	{
		$$ = &ast.CommitStmt{CompletionType: $3.(ast.CompletionType)}
	}
`, ""},
	{"parser.y", `RollbackStmt:
	"ROLLBACK"
	{
		$$ = &ast.RollbackStmt{}
	}
|	"ROLLBACK" CompletionTypeWithinTransaction
	{
		$$ = &ast.RollbackStmt{CompletionType: $2.(ast.CompletionType)}
	}
|	"ROLLBACK" "TO" Identifier
	{
		$$ = &ast.RollbackStmt{SavepointName: $3}
	}
|	"ROLLBACK" "TO" "SAVEPOINT" Identifier
	{
		$$ = &ast.RollbackStmt{SavepointName: $4}
	}
`, `RollbackStmt:
	"ROLLBACK" WorkOpt
	{
		$$ = &ast.RollbackStmt{}
	}
|	"ROLLBACK" WorkOpt CompletionTypeWithinTransaction
	{
		$$ = &ast.RollbackStmt{CompletionType: $3.(ast.CompletionType)}
	}
|	"ROLLBACK" WorkOpt "TO" Identifier
	{
		$$ = &ast.RollbackStmt{SavepointName: $4}
	}
|	"ROLLBACK" WorkOpt "TO" "SAVEPOINT" Identifier
	{
		$$ = &ast.RollbackStmt{SavepointName: $5}
	}
`, ""},
	// START TRANSACTION with two characteristics. Whoever runs it finds the snapshot in the text.
	{"parser.y", `|	"START" "TRANSACTION" "WITH" "CAUSAL" "CONSISTENCY" "ONLY"
`, `|	"START" "TRANSACTION" "WITH" "CONSISTENT" "SNAPSHOT" ',' "READ" "ONLY"
	{
		$$ = &ast.BeginStmt{
			ReadOnly: true,
		}
	}
|	"START" "TRANSACTION" "READ" "ONLY" ',' "WITH" "CONSISTENT" "SNAPSHOT"
	{
		$$ = &ast.BeginStmt{
			ReadOnly: true,
		}
	}
|	"START" "TRANSACTION" "WITH" "CONSISTENT" "SNAPSHOT" ',' "READ" "WRITE"
	{
		$$ = &ast.BeginStmt{}
	}
|	"START" "TRANSACTION" "READ" "WRITE" ',' "WITH" "CONSISTENT" "SNAPSHOT"
	{
		$$ = &ast.BeginStmt{}
	}
|	"START" "TRANSACTION" "WITH" "CAUSAL" "CONSISTENCY" "ONLY"
`, ""},
	// CAST(x AS DOUBLE PRECISION)
	{"parser.y", `|	"DOUBLE"
	{
		tp := types.NewFieldType(mysql.TypeDouble)
		flen, decimal := mysql.GetDefaultFieldLengthAndDecimalForCast(mysql.TypeDouble)
`, `|	"DOUBLE" PrecisionOpt
	{
		tp := types.NewFieldType(mysql.TypeDouble)
		flen, decimal := mysql.GetDefaultFieldLengthAndDecimalForCast(mysql.TypeDouble)
`, ""},
	// x SOUNDS LIKE y
	{"misc.go", `	"STORAGE": `, `	"SOUNDS":                         sounds,
	"STORAGE": `, ""},
	{"parser.y", `	storage                    "STORAGE"
`, `	sounds                     "SOUNDS"
	storage                    "STORAGE"
`, ""},
	{"parser.y", `|	BitExpr LikeOrNotOp SimpleExpr LikeOrIlikeEscapeOpt
`, `|	BitExpr "SOUNDS" "LIKE" BitExpr
	{
		soundex := ast.NewCIStr("SOUNDEX")
		$$ = &ast.BinaryOperationExpr{
			Op: opcode.EQ,
			L:  &ast.FuncCallExpr{FnName: soundex, Args: []ast.ExprNode{$1}},
			R:  &ast.FuncCallExpr{FnName: soundex, Args: []ast.ExprNode{$4}},
		}
	}
|	BitExpr LikeOrNotOp SimpleExpr LikeOrIlikeEscapeOpt
`, ""},
	{"parser.y", `		$$ = &ast.FuncCallExpr{FnName: ast.NewCIStr(ast.JSONMemberOf), Args: []ast.ExprNode{$1, $4}}
	}
|	BitExpr
`, `		$$ = &ast.FuncCallExpr{FnName: ast.NewCIStr(ast.JSONMemberOf), Args: []ast.ExprNode{$1, $4}}
	}
|	BitExpr %prec lowerThanEq
`, ""},
	{"parser.y", ` is like ilike in
`, ` is like ilike in sounds
`, ""},
	// LIKE '...' ESCAPE 0x21. See overrides.rs.
	{"parser.y", `LikeOrIlikeEscapeOpt:
`, `LikeOrIlikeEscapeOpt:
	"ESCAPE" hexLit
	{
		$$ = &likeEscapeSpec{escape: $2.(ast.BinaryLiteral).ToString(), explicit: true}
	}
|	"ESCAPE" bitLit
	{
		$$ = &likeEscapeSpec{escape: $2.(ast.BinaryLiteral).ToString(), explicit: true}
	}
|
`, ""},
	// SELECT a INTO @a FROM t, and INTO @a at the end
	{"ast/dml.go", `	FieldsInfo *FieldsClause
	LinesInfo  *LinesClause
}

// Restore implements Node interface.
func (n *SelectIntoOption)`, `	FieldsInfo *FieldsClause
	LinesInfo  *LinesClause
	// Vars are user variables, or variables of a routine, that get the values of the row.
	Vars []*ColumnNameOrUserVar
	// Twice tells that the query has two of them.
	Twice bool
}

// Restore implements Node interface.
func (n *SelectIntoOption)`, ""},
	{"ast/dml.go", `	if n.Tp != SelectIntoOutfile {
`, `	if n.Tp == SelectIntoVars {
		ctx.WriteKeyWord("INTO ")
		for i, v := range n.Vars {
			if i > 0 {
				ctx.WritePlain(",")
			}
			if err := v.Restore(ctx); err != nil {
				return err
			}
		}
		return nil
	}
	if n.Tp != SelectIntoOutfile {
`, ""},
	{"parser.y", `	SelectStmtIntoOption                   "SELECT statement into clause"
`, `	SelectInto                             "INTO of a SELECT statement"
	SelectStmtIntoOption                   "SELECT statement into clause"
`, ""},
	{"parser.y", `%precedence empty
`, `%precedence empty
%precedence lowerThanInto
%precedence into
`, ""},
	{"parser.y", `	"SELECT" SelectStmtOpts SelectStmtFieldList HavingClause
	{
`, `	"SELECT" SelectStmtOpts SelectStmtFieldList HavingClause SelectInto
	{
		st := &ast.SelectStmt{
			SelectStmtOpts: $2.(*ast.SelectStmtOpts),
			Distinct:       $2.(*ast.SelectStmtOpts).Distinct,
			Fields:         $3.(*ast.FieldList),
			Kind:           ast.SelectStmtKindSelect,
			SelectIntoOpt:  $5.(*ast.SelectIntoOption),
		}
		if st.SelectStmtOpts.TableHints != nil {
			st.TableHints = st.SelectStmtOpts.TableHints
		}
		if $4 != nil {
			st.Having = $4.(*ast.HavingClause)
		}
		$$ = st
	}
|	"SELECT" SelectStmtOpts SelectStmtFieldList HavingClause %prec lowerThanInto
	{
`, ""},
	{"parser.y", `SelectStmtIntoOption:
	{
		$$ = nil
	}
|	"INTO" "OUTFILE"`, `SelectStmtIntoOption:
	{
		$$ = nil
	}
|	SelectInto

SelectInto:
	"INTO" ColumnNameOrUserVariableList
	{
		$$ = &ast.SelectIntoOption{Tp: ast.SelectIntoVars, Vars: $2.([]*ast.ColumnNameOrUserVar)}
	}
|	"INTO" "OUTFILE"`, ""},
	{"parser.y", `			st.SelectIntoOpt = $7.(*ast.SelectIntoOption)
`, `			x := $7.(*ast.SelectIntoOption)
			x.Twice = st.SelectIntoOpt != nil
			st.SelectIntoOpt = x
`, ""},
	{"parser.y", `			st.SelectIntoOpt = $5.(*ast.SelectIntoOption)
`, `			x := $5.(*ast.SelectIntoOption)
			x.Twice = st.SelectIntoOpt != nil
			st.SelectIntoOpt = x
`, ""},
	{"parser.y", `|	SelectStmtFromDualTable SelectStmtGroup OrderByOptional SelectStmtLimitOpt SelectLockOpt SelectStmtIntoOption
	{
		st := $1.(*ast.SelectStmt)
		if $2 != nil {
			st.GroupBy = $2.(*ast.GroupByClause)
		}
		if $3 != nil {
			st.OrderBy = $3.(*ast.OrderByClause)
		}
		if $4 != nil {
			st.Limit = $4.(*ast.Limit)
		}
		if $5 != nil {
			st.LockInfo = $5.(*ast.SelectLockInfo)
		}
		if $6 != nil {
			st.SelectIntoOpt = $6.(*ast.SelectIntoOption)
		}
`, `|	SelectStmtFromDualTable SelectStmtGroup OrderByOptional SelectStmtLimitOpt SelectLockOpt SelectStmtIntoOption
	{
		st := $1.(*ast.SelectStmt)
		if $2 != nil {
			st.GroupBy = $2.(*ast.GroupByClause)
		}
		if $3 != nil {
			st.OrderBy = $3.(*ast.OrderByClause)
		}
		if $4 != nil {
			st.Limit = $4.(*ast.Limit)
		}
		if $5 != nil {
			st.LockInfo = $5.(*ast.SelectLockInfo)
		}
		if $6 != nil {
			x := $6.(*ast.SelectIntoOption)
			x.Twice = st.SelectIntoOpt != nil
			st.SelectIntoOpt = x
		}
`, ""},
	// MATCH is a value like others, and needs no parentheses around the columns.
	{"parser.y", `|	"MATCH" '(' ColumnNameList ')' "AGAINST" '(' BitExpr FulltextSearchModifierOpt ')'
	{
		$$ = &ast.MatchAgainst{
			ColumnNames: $3.([]*ast.ColumnName),
			Against:     $7,
			Modifier:    ast.FulltextSearchModifier($8.(int)),
		}
	}
`, ``, ""},
	{"parser.y", `SimpleExpr:
	SimpleIdent
`, `SimpleExpr:
	SimpleIdent
|	"MATCH" '(' ColumnNameList ')' "AGAINST" '(' BitExpr FulltextSearchModifierOpt ')'
	{
		$$ = &ast.MatchAgainst{
			ColumnNames: $3.([]*ast.ColumnName),
			Against:     $7,
			Modifier:    ast.FulltextSearchModifier($8.(int)),
		}
	}
|	"MATCH" ColumnNameList "AGAINST" '(' BitExpr FulltextSearchModifierOpt ')'
	{
		$$ = &ast.MatchAgainst{
			ColumnNames: $2.([]*ast.ColumnName),
			Against:     $5,
			Modifier:    ast.FulltextSearchModifier($6.(int)),
		}
	}
`, ""},
	// EXPLAIN: INTO @a, FOR SCHEMA s, MariaDB's EXTENDED and PARTITIONS, and none of TiDB's own
	{"parser.y", `|	ExplainSym ExplainableStmt
`, `|	ExplainSym ExplainSpec ExplainableStmt
	{
		x := $2.(*ast.ExplainStmt)
		x.Stmt = $3
		$$ = x
	}
|	ExplainSym ExplainSpec "FOR" DatabaseSym DBName ExplainableStmt
	{
		x := $2.(*ast.ExplainStmt)
		x.Schema = $5
		x.Stmt = $6
		$$ = x
	}
|	ExplainSym ExplainSpec "FOR" "CONNECTION" NUM
	{
		x := $2.(*ast.ExplainStmt)
		$$ = &ast.ExplainForStmt{Format: x.Format, Into: x.Into, Analyze: x.Analyze, ConnectionID: getUint64FromNUM($5)}
	}

ExplainSpec:
	ExplainHow
|	ExplainHow "INTO" singleAtIdentifier
	{
		x := $1.(*ast.ExplainStmt)
		x.Into = $3
		$$ = x
	}

ExplainHow:
	{
		$$ = &ast.ExplainStmt{}
	}
|	ExplainHowFormat
	{
		$$ = &ast.ExplainStmt{Format: $1}
	}
|	"ANALYZE"
	{
		$$ = &ast.ExplainStmt{Analyze: true}
	}
|	"ANALYZE" ExplainHowFormat
	{
		$$ = &ast.ExplainStmt{Format: $2, Analyze: true}
	}
|	"EXTENDED"
	{
		$$ = &ast.ExplainStmt{Column: "filtered"}
	}
|	"PARTITIONS"
	{
		$$ = &ast.ExplainStmt{Column: "partitions"}
	}

ExplainHowFormat:
	"FORMAT" "=" ExplainFormatType
	{
		$$ = $3
	}
|	"FORMAT" "=" stringLit
	{
		$$ = $3
	}

`, `ExplainFormatType:
`},
	{"parser.y", `	ExplainSym "EXPLORE" SelectStmt
`, `	ExplainSym TableName
`, `	{
		$$ = &ast.ExplainStmt{
			Stmt: &ast.ShowStmt{
				Tp:    ast.ShowColumns,
				Table: $2.(*ast.TableName),
			},
		}
	}
|	ExplainSym TableName ColumnName
`},
	{"parser.y", `|	AlterTableStmt
|	ImportIntoStmt

StatementList:
`, `
StatementList:
`, ""},
	{"parser.y", `	ExplainStmt                   "EXPLAIN statement"
`, `	ExplainStmt                   "EXPLAIN statement"
	ExplainSpec                   "how EXPLAIN explains, and where to"
	ExplainHow                    "how EXPLAIN explains"
`, ""},
	{"parser.y", `	ExplainFormatType               "explain format type"
`, `	ExplainFormatType               "explain format type"
	ExplainHowFormat                "the format of EXPLAIN"
`, ""},
	{"ast/misc.go", `	Stmt    StmtNode
	Format  string
	Analyze bool
`, `	Stmt StmtNode
	// Format is empty if none is given.
	Format  string
	Analyze bool
	// Into is the user variable that gets the plan.
	Into string
	// Schema takes the place of the current database.
	Schema string
	// Column is one more column of MariaDB's table.
	Column string
}

// Restore implements Node interface.
`, `func (n *ExplainStmt) Restore`},
	{"ast/misc.go", `	ctx.WriteKeyWord("EXPLAIN ")
	if n.Analyze {
`, `	ctx.WriteKeyWord("EXPLAIN ")
	if n.Analyze {
		ctx.WriteKeyWord("ANALYZE ")
	}
	if n.Format != "" {
		ctx.WriteKeyWord("FORMAT")
		ctx.WritePlain("=")
		ctx.WritePlain(n.Format)
		ctx.WritePlain(" ")
	}
	if n.Into != "" {
		ctx.WriteKeyWord("INTO ")
		ctx.WritePlain(n.Into)
		ctx.WritePlain(" ")
	}
	if n.Schema != "" {
		ctx.WriteKeyWord("FOR SCHEMA ")
		ctx.WriteName(n.Schema)
		ctx.WritePlain(" ")
	}
`, `	if n.Stmt != nil {
		if err := n.Stmt.Restore`},
	{"ast/misc.go", `	Format       string
	ConnectionID uint64
`, `	Format       string
	Into         string
	Analyze      bool
	ConnectionID uint64
`, ""},
}

// changed makes a copy of TiDB's parser with the changes, and its tables. Returns where it is.
func changed(dir string) string {
	to := "work"
	check(os.RemoveAll(to))
	check(os.CopyFS(to, os.DirFS(dir)))
	check(filepath.Walk(to, func(name string, i os.FileInfo, err error) error {
		if err != nil {
			return err
		}
		return os.Chmod(name, i.Mode()|0o200)
	}))
	for _, c := range changes {
		name := filepath.Join(to, c.file)
		s := readFile(name)
		if strings.Count(s, c.old) != 1 {
			log.Fatalf("%s has %d times:\n%s", c.file, strings.Count(s, c.old), c.old)
		}
		at := strings.Index(s, c.old)
		end := at + len(c.old)
		if c.until != "" {
			end = at + strings.Index(s[at:], c.until)
		}
		write(name, s[:at]+c.new+s[end:])
	}
	yacc := exec.Command("go", "run", "./goyacc", "-o", "parser.go", "-p", "yy", "-t", "Parser", "parser.y")
	yacc.Dir, yacc.Stdout, yacc.Stderr = to, os.Stdout, os.Stderr
	check(yacc.Run())
	// So that `dump` can use it.
	check(os.WriteFile("work.mod", []byte(readFile("go.mod")+"\nreplace "+base+" => ./work\n"), 0o644))
	check(os.WriteFile("work.sum", []byte(readFile("go.sum")), 0o644))
	return to
}
