//! Steps on rows that the tests make themselves, without a database.

use fundb_engine::steps::*;
use fundb_engine::*;
use fundb_store::{Arena, OwnedValue, Stop, Value};

fn int(n: i64) -> Operand {
    Operand::Const(Value::int(n).to_owned())
}

fn text(s: &str) -> Operand {
    Operand::Const(Value::string(s.as_bytes()).to_owned())
}

/// Divides, and fails for 0.
fn divide<'a>(_: &mut Context<'_>, _: &'a Arena, v: &[Value<'a>]) -> Result<Value<'a>> {
    match v[1].as_int() {
        0 => Err(Error::raised(1365, "Division by 0")),
        n => Ok(Value::int(v[0].as_int() / n)),
    }
}

fn add<'a>(cx: &mut Context<'_>, _: &'a Arena, v: &[Value<'a>]) -> Result<Value<'a>> {
    cx.warn(1, format!("{}", v[0].as_int()));
    Ok(Value::int(v[0].as_int().wrapping_add(v[1].as_int())))
}

fn never<'a>(_: &mut Context<'_>, _: &'a Arena, _: &[Value<'a>]) -> Result<Value<'a>> {
    Err(Error::raised(0, "the kernel should have done it"))
}

/// Rows of numbers from register 0 on.
fn numbers(rows: &[&[Option<i64>]], width: usize, pipe: Vec<Work>) -> Box<dyn Node> {
    let cell = |v: &Option<i64>| v.map_or(Operand::null(), int);
    Box::new(Values {
        rows: rows.len(),
        columns: rows.first().map_or(0, |r| r.len()),
        base: 0,
        width,
        cells: rows.iter().flat_map(|r| r.iter().map(cell)).collect(),
        programs: vec![],
        pipe: Pipe(pipe),
    })
}

fn up_to(n: i64, width: usize, pipe: Vec<Work>) -> Box<dyn Node> {
    Box::new(Values {
        rows: n as usize,
        columns: 2,
        base: 0,
        width,
        cells: (0..n).flat_map(|i| [int(i), int(i % 7)]).collect(),
        programs: vec![],
        pipe: Pipe(pipe),
    })
}

struct Answer {
    rows: Vec<Vec<OwnedValue>>,
    error: Option<Error>,
    warnings: Vec<String>,
    /// The highest use of memory, and what was left at the end.
    memory: (i64, i64),
}

async fn run_with(plan: &dyn Node, limit: i64, params: Vec<OwnedValue>) -> Answer {
    let account = Account::top("statement", limit);
    let (mut pool, mut numbers) = (Pool::new(64 << 20), Numbers::default());
    let cx = Context::new(&(), params);
    let mut run = Run::new(
        cx,
        account.clone(),
        &mut pool,
        Stop::default(),
        &mut numbers,
    );
    let (mut rows, mut error) = (vec![], None);
    {
        let mut step = plan.start(&mut run).unwrap();
        loop {
            match step.next(&mut run).await {
                Ok(None) => break,
                Ok(Some(mut c)) => {
                    let all = c.selection.iter().map(|&i| c.row(i));
                    rows.extend(all.map(|r| r.iter().map(Value::to_owned).collect()));
                    error = c.check().err();
                    c.recycle(run.pool);
                }
                Err(e) => error = Some(e),
            }
            if error.is_some() {
                break;
            }
        }
    }
    let warnings = run.cx.warnings.iter().map(|w| w.text.to_string()).collect();
    Answer {
        rows,
        error,
        warnings,
        memory: (account.most(), account.used()),
    }
}

async fn run(plan: &dyn Node) -> Answer {
    run_with(plan, 0, vec![]).await
}

/// The first registers of the rows, as text.
fn show(a: &Answer, columns: usize) -> String {
    let show = |v: &OwnedValue| {
        let mut s = vec![];
        v.get().write_text(&mut s);
        String::from_utf8(s).unwrap()
    };
    let rows = a
        .rows
        .iter()
        .map(|r| r[..columns].iter().map(show).collect::<Vec<_>>().join(" "));
    rows.collect::<Vec<_>>().join("; ")
}

fn call(f: Function, args: Vec<Operand>, to: u32) -> Op {
    Op::Call {
        strict: false,
        text: None,
        f,
        args: args.into(),
        to,
    }
}

fn pair(kernel: Kernel, f: Function, l: Operand, r: Operand, to: u32) -> Op {
    Op::Pair {
        kernel,
        f,
        strict: true,
        args: [l, r],
        to,
    }
}

use Operand::Reg as R;

#[tokio::test]
async fn expressions() {
    let rows: &[&[Option<i64>]] = &[
        &[Some(1), Some(2)],
        &[Some(5), None],
        &[Some(6), Some(3)],
        &[None, Some(1)],
    ];
    let less = pair(Kernel::Ints(Cmp::Lt), never, R(0), R(1), 2);
    let sum = pair(Kernel::AddInts, never, R(0), R(1), 3);
    let plan = numbers(rows, 8, vec![Work::Compute(Program(vec![less, sum]))]);
    let a = run(&*plan).await;
    assert_eq!(
        show(&a, 4),
        "1 2 1 3; 5 NULL NULL NULL; 6 3 0 9; NULL 1 NULL NULL"
    );

    // What does not fit goes to the function.
    let sum = pair(Kernel::AddInts, add, int(i64::MAX), R(0), 2);
    let a = run(&*numbers(rows, 8, vec![Work::Compute(Program(vec![sum]))])).await;
    assert_eq!(a.warnings.len(), 3);

    // AND and OR evaluate the right side only if it is needed: 1 / 0 would fail.
    let logic = |or: bool| {
        let left = Op::IsNull {
            of: R(1),
            not: !or,
            to: 2,
        };
        let rest = Box::new(Program(vec![call(divide, vec![int(6), R(1)], 3)]));
        let (left2, right, to) = (R(2), R(3), 4);
        let op = match or {
            true => Op::Or {
                left: left2,
                rest,
                right,
                to,
            },
            false => Op::And {
                left: left2,
                rest,
                right,
                to,
            },
        };
        vec![Work::Compute(Program(vec![left, op]))]
    };
    let rows: &[&[Option<i64>]] = &[&[Some(1), Some(2)], &[Some(5), None], &[Some(6), Some(30)]];
    for (or, want) in [(true, "1; 1; 0"), (false, "1; 0; 0")] {
        let a = run(&*numbers(rows, 8, logic(or))).await;
        assert!(a.error.is_none());
        let fifth: Vec<_> = a.rows.iter().map(|r| r[4].n.to_string()).collect();
        assert_eq!(fifth.join("; "), want);
    }

    let case = Op::Case {
        arms: Box::new([Arm {
            when: Program::default(),
            test: R(1),
            present: true,
            then: Program(vec![call(divide, vec![R(0), R(1)], 2)]),
            value: R(2),
        }]),
        other: Box::new((Program::default(), text("none"))),
        to: 0,
    };
    let a = run(&*numbers(rows, 8, vec![Work::Compute(Program(vec![case]))])).await;
    assert_eq!(show(&a, 1), "0; none; 0");
}

#[tokio::test]
async fn errors_count_when_their_row_is_reached() {
    // 10 / (3 - i) fails at row 3, and 10 / (i - 1) at row 1, which is computed later.
    let work = |second: bool| {
        let mut p = vec![
            pair(Kernel::SubtractInts, never, int(3), R(0), 2),
            call(divide, vec![int(10), R(2)], 3),
        ];
        if second {
            p.push(pair(Kernel::SubtractInts, never, R(0), int(1), 2));
            p.push(call(divide, vec![int(10), R(2)], 4));
        }
        vec![Work::Compute(Program(p))]
    };
    let a = run(&*up_to(10, 6, work(false))).await;
    assert_eq!((a.rows.len(), a.error.is_some()), (3, true));
    let a = run(&*up_to(10, 6, work(true))).await;
    assert_eq!((a.rows.len(), a.error.is_some()), (1, true));
    let limit = |n| Limit {
        below: up_to(10, 6, work(false)),
        skip: int(1),
        count: int(n),
        all: false,
    };
    let a = run(&limit(2)).await;
    assert_eq!((show(&a, 1), a.error.is_some()), ("1; 2".into(), false));
    let a = run(&limit(3)).await;
    assert_eq!((show(&a, 1), a.error.is_some()), ("1; 2".into(), true));
}

#[tokio::test]
async fn groups() {
    for ordered in [false, true] {
        for (by, count) in [(vec![R(1)], 7), (vec![R(0)], 5000), (vec![], 1)] {
            let by = match (ordered, count) {
                (true, 7) => continue,
                _ => by,
            };
            let first = if by.is_empty() {
                vec![int(0)]
            } else {
                by.clone()
            };
            let out = |aggregate: Box<dyn Aggregate>, of: Vec<Operand>, distinct| Output {
                of,
                aggregate,
                distinct,
            };
            let plan = Group {
                below: up_to(5000, 2, vec![]),
                keys: by,
                first,
                outputs: vec![
                    out(Box::new(Count), vec![], false),
                    out(Box::new(Sum { scale: Some(0) }), vec![R(0)], false),
                    out(Box::new(Extreme { largest: true }), vec![R(0)], false),
                    out(Box::new(Count), vec![R(1)], true),
                ],
                ordered,
                width: 5,
                pipe: Pipe::default(),
            };
            let a = run(&plan).await;
            assert_eq!(a.rows.len(), count, "{ordered}");
            let total: i64 = a.rows.iter().map(|r| r[2].n as i64).sum();
            assert_eq!(total, 4999 * 2500);
            assert_eq!(a.rows.iter().map(|r| r[1].n).sum::<u64>(), 5000);
            for (i, r) in a.rows.iter().enumerate() {
                let want = if count == 1 { 7 } else { 1 };
                assert_eq!(r[4].n, want, "group {i}");
                if count == 5000 {
                    assert_eq!((r[0].n, r[3].n), (i as u64, i as u64));
                }
            }
            assert_eq!(a.memory.1, 0);
        }
    }
    let none = Group {
        below: numbers(&[], 1, vec![]),
        keys: vec![],
        first: vec![],
        outputs: vec![
            Output {
                of: vec![],
                aggregate: Box::new(Count),
                distinct: false,
            },
            Output {
                of: vec![R(0)],
                aggregate: Box::new(Sum { scale: None }),
                distinct: false,
            },
        ],
        ordered: false,
        width: 2,
        pipe: Pipe::default(),
    };
    assert_eq!(show(&run(&none).await, 2), "0 NULL");
}

#[tokio::test]
async fn sorts() {
    for most in [None, Some(5), Some(3000)] {
        let plan = Sort {
            below: up_to(10_000, 2, vec![]),
            by: vec![
                SortKey {
                    of: R(1),
                    descends: true,
                },
                SortKey {
                    of: R(0),
                    descends: false,
                },
            ],
            take: vec![R(0), R(1)],
            width: 3,
            most: most.map(|n| (int(n - 1), int(1))),
        };
        let a = run(&plan).await;
        let mut want: Vec<(i64, i64)> = (0..10_000).map(|i| (-(i % 7), i)).collect();
        want.sort();
        want.truncate(most.unwrap_or(10_000) as usize);
        let got: Vec<(i64, i64)> = a
            .rows
            .iter()
            .map(|r| (-(r[1].n as i64), r[0].n as i64))
            .collect();
        assert!(got == want);
        assert_eq!(a.memory.1, 0);
    }
}

#[tokio::test]
async fn joins() {
    let left: &[&[Option<i64>]] = &[&[Some(1)], &[Some(2)], &[None], &[Some(3)], &[Some(2)]];
    let right: &[&[Option<i64>]] = &[
        &[Some(2), Some(20)],
        &[Some(3), Some(30)],
        &[Some(2), Some(21)],
        &[None, Some(0)],
    ];
    let even = vec![Work::Filter(
        Program(vec![pair(Kernel::Ints(Cmp::Ne), never, R(2), int(30), 3)]),
        R(3),
    )];
    let join = |kind, on: Vec<Work>| HashJoin {
        left: numbers(left, 1, vec![]),
        right: numbers(right, 2, vec![]),
        left_keys: vec![R(0)],
        right_keys: vec![R(0)],
        take: vec![R(0), R(1)],
        base: 1,
        width: 4,
        kind,
        on: Pipe(on),
        pipe: Pipe::default(),
    };
    for (kind, want) in [
        (JoinKind::Inner, "2 2 20; 2 2 21; 3 3 30; 2 2 20; 2 2 21"),
        (
            JoinKind::Left,
            "1 NULL NULL; 2 2 20; 2 2 21; NULL NULL NULL; 3 3 30; 2 2 20; 2 2 21",
        ),
        (JoinKind::Semi, "2 2 20; 3 3 30; 2 2 20"),
        (JoinKind::Anti, "1 NULL NULL; NULL NULL NULL"),
    ] {
        assert_eq!(show(&run(&join(kind, vec![])).await, 3), want, "{kind:?}");
    }
    for (kind, want) in [
        (
            JoinKind::Left,
            "1 NULL NULL; 2 2 20; 2 2 21; NULL NULL NULL; 3 NULL NULL; 2 2 20; 2 2 21",
        ),
        (JoinKind::Semi, "2 2 20; 2 2 20"),
        (JoinKind::Anti, "1 NULL NULL; NULL NULL NULL; 3 NULL NULL"),
    ] {
        assert_eq!(
            show(&run(&join(kind, even.clone())).await, 3),
            want,
            "{kind:?}"
        );
    }

    // Many pairs for each row, which come in several chunks.
    for kind in [
        JoinKind::Inner,
        JoinKind::Left,
        JoinKind::Semi,
        JoinKind::Anti,
    ] {
        let last = pair(Kernel::Ints(Cmp::Eq), never, R(2), int(2999), 4);
        let plan = HashJoin {
            left: up_to(70, 2, vec![]),
            right: up_to(3000, 2, vec![]),
            left_keys: vec![],
            right_keys: vec![],
            take: vec![R(0), R(1)],
            base: 2,
            width: 5,
            kind,
            on: Pipe(vec![Work::Filter(Program(vec![last]), R(4))]),
            pipe: Pipe::default(),
        };
        let a = run(&plan).await;
        let rows = if kind == JoinKind::Anti { 0 } else { 70 };
        assert_eq!(a.rows.len(), rows, "{kind:?}");
        assert!(
            a.rows
                .iter()
                .enumerate()
                .all(|(i, r)| (r[0].n, r[2].n) == (i as u64, 2999))
        );
        assert_eq!(a.memory.1, 0);
    }
}

#[tokio::test]
async fn subqueries() {
    let outer: &[&[Option<i64>]] = &[&[Some(1)], &[Some(5)], &[None], &[Some(5)], &[Some(8)]];
    // The rows of the inner one that are equal to the parameter.
    let equal = |kernel| {
        let p = Program(vec![pair(kernel, never, R(1), Operand::Param(0), 2)]);
        up_to(7, 3, vec![Work::Filter(p, R(2))])
    };
    let apply = |inner, reduce| Apply {
        below: numbers(outer, 2, vec![]),
        when: None,
        outer: vec![(R(0), 0)],
        inner,
        reduce,
        to: 1,
        pipe: Pipe::default(),
    };
    let many = || Raised {
        code: 1242,
        text: "Subquery returns more than 1 row".into(),
    };
    let a = run(&apply(
        equal(Kernel::Ints(Cmp::Eq)),
        Reduce::Value(R(0), many()),
    ))
    .await;
    assert_eq!(show(&a, 2), "1 1; 5 5; NULL NULL; 5 5; 8 NULL");
    let a = run(&apply(equal(Kernel::Ints(Cmp::Eq)), Reduce::Exists)).await;
    assert_eq!(show(&a, 2), "1 1; 5 1; NULL 0; 5 1; 8 0");
    let a = run(&apply(
        equal(Kernel::Ints(Cmp::Gt)),
        Reduce::Value(R(0), many()),
    ))
    .await;
    assert_eq!(show(&a, 2), "");
    assert!(matches!(a.error, Some(Error::Raised(r)) if r.code == 1242));

    let values: &[&[Option<i64>]] = &[&[Some(5)], &[None]];
    for (values, want) in [
        (values, "1 NULL; 5 1; NULL NULL; 5 1; 8 NULL"),
        (&values[..1], "1 0; 5 1; NULL NULL; 5 1; 8 0"),
        (&[], "1 0; 5 0; NULL 0; 5 0; 8 0"),
    ] {
        let plan = Member {
            below: numbers(outer, 2, vec![]),
            when: None,
            of: vec![R(0)],
            inner: numbers(values, 1, vec![]),
            values: vec![R(0)],
            to: 1,
            pipe: Pipe::default(),
        };
        assert_eq!(show(&run(&plan).await, 2), want);
    }
}

#[tokio::test]
async fn others() {
    let plan = Distinct {
        below: Box::new(Append(vec![up_to(20, 2, vec![]), up_to(9, 2, vec![])])),
        of: vec![R(1)],
    };
    assert_eq!(show(&run(&plan).await, 1), "0; 1; 2; 3; 4; 5; 6");
}

#[tokio::test]
async fn memory_has_a_limit() {
    let sort = Sort {
        below: up_to(200_000, 2, vec![]),
        by: vec![SortKey {
            of: R(0),
            descends: true,
        }],
        take: vec![R(0), R(1)],
        width: 2,
        most: None,
    };
    let a = run_with(&sort, 4 << 20, vec![]).await;
    assert!(matches!(a.error, Some(Error::Memory("statement"))));
    assert!(a.memory.0 <= 4 << 20 && a.memory.1 == 0);
    let first = Sort {
        most: Some((int(0), int(10))),
        ..sort
    };
    assert_eq!(run_with(&first, 4 << 20, vec![]).await.rows.len(), 10);
}

#[tokio::test]
async fn can_be_stopped() {
    let stop = Stop::default();
    stop.stop();
    let (mut pool, mut numbers) = (Pool::new(1 << 20), Numbers::default());
    let account = Account::top("statement", 0);
    let mut run = Run::new(
        Context::new(&(), vec![]),
        account,
        &mut pool,
        stop,
        &mut numbers,
    );
    let plan = up_to(5, 2, vec![]);
    let mut step = plan.start(&mut run).unwrap();
    assert!(matches!(step.next(&mut run).await, Err(Error::Stopped)));
}

/// Partitions of all sizes, over the borders of chunks, against simple loops.
#[tokio::test]
async fn windows() {
    // (partition, order, value)
    let mut rows: Vec<(i64, i64, Option<i64>)> = vec![];
    for (p, n) in [1, 5, 700, 1100, 2, 3000, 90].into_iter().enumerate() {
        for i in 0..n {
            let v = (i * 7919 + n) % 101;
            rows.push((p as i64, i / 3 * 2, (v % 5 != 0).then_some(v)));
        }
    }
    let cells: Vec<[Option<i64>; 5]> = rows
        .iter()
        .map(|r| [Some(r.0), Some(r.1), r.2, Some(r.1 - 4), Some(r.1 + 3)])
        .collect();
    let cells: Vec<&[Option<i64>]> = cells.iter().map(|c| &c[..]).collect();
    let by = |r| SortKey {
        of: R(r),
        descends: false,
    };
    // The frame is from some number of rows, or of the order, before to one behind.
    let count = |n, after| Bound::Rows { by: int(n), after };
    let order = |limit| Bound::Value {
        value: R(1),
        limit: R(limit),
        descends: false,
    };
    type Make = Box<dyn Fn() -> Frame>;
    type IsIn = Box<dyn Fn((i64, i64), (i64, i64)) -> bool>;
    let frames: Vec<(Make, IsIn)> = vec![
        (
            Box::new(move || Frame {
                first: count(5, false),
                last: count(2, true),
            }),
            Box::new(|(k, _), (j, _)| j >= k - 5 && j <= k + 2),
        ),
        (
            Box::new(move || Frame {
                first: count(3, true),
                last: count(1, true),
            }),
            Box::new(|_, _| false),
        ),
        (
            Box::new(|| Frame {
                first: Bound::Unbounded,
                last: Bound::Peers,
            }),
            Box::new(|(_, o), (_, p)| p <= o),
        ),
        (
            Box::new(move || Frame {
                first: order(3),
                last: order(4),
            }),
            Box::new(|(_, o), (_, p)| p >= o - 4 && p <= o + 3),
        ),
    ];
    for (n, (frame, is_in)) in frames.iter().enumerate() {
        let sum = Sum { scale: Some(0) };
        let functions = [
            Over::Aggregate(vec![R(2)], Box::new(sum), frame()),
            Over::Aggregate(vec![R(2)], Box::new(Sum { scale: None }), frame()),
            Over::Aggregate(vec![R(2)], Box::new(Count), frame()),
            Over::Aggregate(vec![R(2)], Box::new(Extreme { largest: false }), frame()),
            Over::Aggregate(vec![R(2)], Box::new(Extreme { largest: true }), frame()),
            Over::First(R(2), frame()),
            Over::Last(R(2), frame()),
            Over::Nth(
                R(2),
                int(2),
                Raised {
                    code: 0,
                    text: "".into(),
                },
                frame(),
            ),
            Over::Shifted {
                of: R(2),
                by: int(1500),
                after: n % 2 == 0,
                other: R(0),
            },
            Over::Rank,
        ];
        let plan = Window {
            below: Box::new(Sort {
                below: numbers(&cells, 5, vec![]),
                by: vec![by(0), by(1)],
                take: (0..5).map(R).collect(),
                width: 15,
                most: None,
            }),
            partition: vec![R(0)],
            order: vec![R(1)],
            functions: functions.into_iter().zip(5..).collect(),
            pipe: Pipe::default(),
        };
        let a = run(&plan).await;
        assert!(a.error.is_none() && a.memory.1 == 0, "{:?}", a.error);
        assert_eq!(a.rows.len(), rows.len());
        let mut begin = 0;
        for (i, r) in rows.iter().enumerate() {
            if rows[begin].0 != r.0 {
                begin = i;
            }
            let part = rows[begin..].iter().take_while(|q| q.0 == r.0);
            let part: Vec<_> = part.enumerate().map(|(j, q)| (j as i64, q)).collect();
            let k = (i - begin) as i64;
            let of = part.iter().filter(|(j, q)| is_in((k, r.1), (*j, q.1)));
            let all: Vec<Option<i64>> = of.map(|(_, q)| q.2).collect();
            let known: Vec<i64> = all.iter().flatten().copied().collect();
            let sum = (!known.is_empty()).then(|| known.iter().sum::<i64>());
            let other = if n % 2 == 0 { k + 1500 } else { k - 1500 };
            let other = usize::try_from(other).ok().and_then(|o| part.get(o));
            let want = [
                sum,
                sum,
                Some(known.len() as i64),
                known.iter().min().copied(),
                known.iter().max().copied(),
                all.first().copied().flatten(),
                all.last().copied().flatten(),
                all.get(1).copied().flatten(),
                other.map_or(Some(r.0), |(_, q)| q.2),
                Some(1 + part.iter().filter(|(_, q)| q.1 < r.1).count() as i64),
            ];
            let of = |v: &OwnedValue| {
                let v = v.get();
                (!v.is_null()).then(|| v.as_float() as i64)
            };
            let got: Vec<Option<i64>> = a.rows[i][5..].iter().map(of).collect();
            assert_eq!(got, want, "frame {n}, row {i}");
        }
    }
}
