package main

import (
	"log"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
)

// change is an addition to TiDB's parser: what stands in a file, and what takes its place.
type change struct{ file, old, new string }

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
`},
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
`},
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
`},
	// SHOW STORAGE ENGINES, SHOW LOCAL VARIABLES
	{"parser.y", `ShowTargetFilterable:
	"ENGINES"
`, `ShowTargetFilterable:
	"STORAGE" "ENGINES"
	{
		$$ = &ast.ShowStmt{Tp: ast.ShowEngines}
	}
|	"ENGINES"
`},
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
`},
	// BEGIN WORK, COMMIT WORK, ROLLBACK WORK
	{"misc.go", `	"WITHOUT": `, `	"WORK":                           work,
	"WITHOUT": `},
	{"parser.y", `	workload                   "WORKLOAD"
`, `	work                       "WORK"
	workload                   "WORKLOAD"
`},
	{"parser.y", `	PrimaryOpt          "Optional primary keyword"
`, `	PrimaryOpt          "Optional primary keyword"
	WorkOpt             "WORK or empty"
	PrecisionOpt        "PRECISION or empty"
`},
	{"parser.y", `PrimaryOpt:
`, `WorkOpt:
	{}
|	"WORK"

PrecisionOpt:
	{}
|	"PRECISION"

PrimaryOpt:
`},
	{"parser.y", `|	"DUPLICATE"
|	"DYNAMIC"
`, `|	"DUPLICATE"
|	"WORK"
|	"SOUNDS"
|	"DYNAMIC"
`},
	{"parser.y", `BeginTransactionStmt:
	"BEGIN"
`, `BeginTransactionStmt:
	"BEGIN" WorkOpt
`},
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
`},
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
`},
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
`},
	// CAST(x AS DOUBLE PRECISION)
	{"parser.y", `|	"DOUBLE"
	{
		tp := types.NewFieldType(mysql.TypeDouble)
		flen, decimal := mysql.GetDefaultFieldLengthAndDecimalForCast(mysql.TypeDouble)
`, `|	"DOUBLE" PrecisionOpt
	{
		tp := types.NewFieldType(mysql.TypeDouble)
		flen, decimal := mysql.GetDefaultFieldLengthAndDecimalForCast(mysql.TypeDouble)
`},
	// x SOUNDS LIKE y
	{"misc.go", `	"STORAGE": `, `	"SOUNDS":                         sounds,
	"STORAGE": `},
	{"parser.y", `	storage                    "STORAGE"
`, `	sounds                     "SOUNDS"
	storage                    "STORAGE"
`},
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
`},
	{"parser.y", `		$$ = &ast.FuncCallExpr{FnName: ast.NewCIStr(ast.JSONMemberOf), Args: []ast.ExprNode{$1, $4}}
	}
|	BitExpr
`, `		$$ = &ast.FuncCallExpr{FnName: ast.NewCIStr(ast.JSONMemberOf), Args: []ast.ExprNode{$1, $4}}
	}
|	BitExpr %prec lowerThanEq
`},
	{"parser.y", ` is like ilike in
`, ` is like ilike in sounds
`},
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
`},
	// MATCH is a value like others, and needs no parentheses around the columns.
	{"parser.y", `|	"MATCH" '(' ColumnNameList ')' "AGAINST" '(' BitExpr FulltextSearchModifierOpt ')'
	{
		$$ = &ast.MatchAgainst{
			ColumnNames: $3.([]*ast.ColumnName),
			Against:     $7,
			Modifier:    ast.FulltextSearchModifier($8.(int)),
		}
	}
`, ``},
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
`},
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
		write(name, strings.Replace(s, c.old, c.new, 1))
	}
	yacc := exec.Command("go", "run", "./goyacc", "-o", "parser.go", "-p", "yy", "-t", "Parser", "parser.y")
	yacc.Dir, yacc.Stdout, yacc.Stderr = to, os.Stdout, os.Stderr
	check(yacc.Run())
	// So that `dump` can use it.
	check(os.WriteFile("work.mod", []byte(readFile("go.mod")+"\nreplace "+base+" => ./work\n"), 0o644))
	check(os.WriteFile("work.sum", []byte(readFile("go.sum")), 0o644))
	return to
}
