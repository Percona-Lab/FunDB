use super::*;

fn doc(s: &str) -> Vec<u8> {
    let mut b = Builder::default();
    parse(s.as_bytes(), &mut b).unwrap_or_else(|e| panic!("{s}: {e:?}"));
    b.doc().0.to_vec()
}

fn shown(d: Doc) -> String {
    let mut out = vec![];
    d.write(&mut out);
    String::from_utf8(out).unwrap()
}

#[test]
fn texts_come_back_in_normal_form() {
    for (given, want) in [
        ("null", "null"),
        (" [ ] ", "[]"),
        ("{}", "{}"),
        (
            r#"{"b":1,"aa":2,"a":[1,2.0,1e3,"x",null,true]}"#,
            r#"{"a": [1, 2.0, 1000.0, "x", null, true], "b": 1, "aa": 2}"#,
        ),
        (r#"{"a":1,"b":3,"a":2}"#, r#"{"a": 2, "b": 3}"#),
        (
            "[-0, -0.0, 127, 128, -128, -129, 9223372036854775807, -9223372036854775808, 18446744073709551615, 18446744073709551616]",
            "[0, -0.0, 127, 128, -128, -129, 9223372036854775807, -9223372036854775808, 18446744073709551615, 1.8446744073709552e19]",
        ),
        (
            r#""\u00e9\ud83d\ude00\u0001\/\"\\\n""#,
            "\"é😀\\u0001/\\\"\\\\\\n\"",
        ),
        (
            r#"{"a": {"c": {"b": [[1]], "a": {}}}, "": ""}"#,
            r#"{"": "", "a": {"c": {"a": {}, "b": [[1]]}}}"#,
        ),
    ] {
        assert_eq!(shown(Doc(&doc(given))), want);
        assert_eq!(doc(want), doc(given));
    }
    // More than fits one or two bytes.
    for n in [100, 300, 70_000] {
        let list: Vec<String> = (0..n).map(|i| i.to_string()).collect();
        let text = format!("[{}]", list.join(", "));
        assert_eq!(shown(Doc(&doc(&text))), text);
        let text = format!(r#"{{"a": "{}", "b": {text}}}"#, "x".repeat(n));
        assert_eq!(shown(Doc(&doc(&text))), text);
    }
}

#[test]
fn faults_have_places() {
    for (s, text, at) in [
        ("", "The document is empty.", 0),
        ("[1,]", "Invalid value.", 3),
        ("[1 2]", "Missing a comma or ']' after an array element.", 3),
        ("{1:2}", "Missing a name for object member.", 1),
        (
            "1 2",
            "The document root must not be followed by other values.",
            2,
        ),
        (
            r#""\ud800x""#,
            "The surrogate pair in string is invalid.",
            7,
        ),
        ("1e999", "Number too big to be stored in double.", 5),
    ] {
        let e = parse(s.as_bytes(), &mut Builder::default());
        assert_eq!(e, Err(Fault { text, at }), "{s}");
    }
    let deep = |n| "[".repeat(n) + &"]".repeat(n);
    assert_eq!(Doc(&doc(&deep(100))).depth(), 100);
    let e = parse(deep(101).as_bytes(), &mut Builder::default());
    assert_eq!(e.unwrap_err().text, TOO_DEEP);
}

#[test]
fn paths_lead_to_parts() {
    let d = doc(r#"{"a": [1, {"b": 2, "c": [3, 4]}, 5], "b": {"b": 6}, "é f": 7}"#);
    for (path, want) in [("$", 1), ("$.a[1].b", 1), ("$.a[last].x", 0)] {
        let p = Path::parse(path.as_bytes()).unwrap();
        assert_eq!(p.one(Doc(&d)).iter().count(), want, "{path}");
    }
    for (path, want) in [
        ("$.a[1].b", "$.a[1].b=2"),
        (" $ . a [ last - 1 ] . c [*]", "$.a[1].c[0]=3 $.a[1].c[1]=4"),
        (
            "$.a[1 to last]",
            "$.a[1]={\"b\": 2, \"c\": [3, 4]} $.a[2]=5",
        ),
        ("$**.b", "$.b={\"b\": 6} $.a[1].b=2 $.b.b=6"),
        ("$.*.b", "$.b.b=6"),
        ("$.\"\\u00e9 f\"[0]", "$.\"é f\"=7"),
        ("$.a[7]", ""),
        ("$.a[last-7]", ""),
    ] {
        let mut out = vec![];
        let p = Path::parse(path.as_bytes()).unwrap();
        let same = walk_all(&p, Doc(&d), &mut out);
        assert_eq!(out.join(" "), want, "{path}");
        assert!(same);
    }
    for (path, at) in [
        ("", 0),
        ("a", 1),
        ("$.", 2),
        ("$.1", 3),
        ("$[1", 3),
        ("$**", 3),
        ("$[2 to 1]", 8),
        ("$*", 2),
    ] {
        assert_eq!(Path::parse(path.as_bytes()), Err(at), "{path}");
    }
}

fn walk_all(p: &Path, d: Doc, out: &mut Vec<String>) -> bool {
    path::walk(d, &p.legs, true, &mut vec![], &mut |d, steps| {
        let mut at = vec![];
        write_path(steps, &mut at);
        out.push(format!("{}={}", String::from_utf8(at).unwrap(), shown(d)));
        true
    })
}

#[test]
fn order_and_keys_agree() {
    let list = [
        "null",
        "-1e300",
        "-12.5",
        "-12",
        "-0.001",
        "0",
        "1e-7",
        "0.5",
        "1",
        "1.5",
        "9",
        "10",
        "18446744073709551615",
        "1e30",
        "\"\"",
        "\"A\"",
        "\"a\"",
        "\"a\\u0000\"",
        "\"b\"",
        "{}",
        r#"{"a": 1}"#,
        r#"{"a": 2}"#,
        r#"{"b": 1}"#,
        r#"{"a": 1, "b": 1}"#,
        "[]",
        "[1]",
        "[1, 0]",
        "[2]",
        "false",
        "true",
    ];
    for (i, a) in list.iter().enumerate() {
        for (j, b) in list.iter().enumerate() {
            let (x, y) = (doc(a), doc(b));
            assert_eq!(compare(Doc(&x), Doc(&y)), i.cmp(&j), "{a} {b}");
            let (mut k, mut l) = (vec![], vec![]);
            put_key(&mut k, Doc(&x));
            put_key(&mut l, Doc(&y));
            assert_eq!(k.cmp(&l), i.cmp(&j), "{a} {b}");
        }
    }
    let same = |a: &str, b: &str| compare(Doc(&doc(a)), Doc(&doc(b))).is_eq();
    assert!(same("[1, {\"a\": 100}]", "[1.0, {\"a\": 1e2}]"));
}

#[test]
fn parts_can_be_replaced() {
    let d = doc(r#"{"a": [1, 2], "b": {"c": null}}"#);
    for (path, want) in [
        ("$.a[last]", r#"{"a": [1, "x"], "b": {"c": null}}"#),
        ("$.b.c[0]", r#"{"a": [1, 2], "b": {"c": "x"}}"#),
        ("$", r#""x""#),
    ] {
        let mut b = Builder::default();
        let p = Path::parse(path.as_bytes()).unwrap();
        assert!(b.replace(Doc(&d), &p.legs, &mut |b, _| {
            b.text(b"x");
            true
        }));
        assert_eq!(shown(b.doc()), want);
    }
    let mut b = Builder::default();
    let p = Path::parse(b"$.a[0]").unwrap();
    assert!(b.replace(Doc(&d), &p.legs, &mut |_, _| true));
    assert_eq!(shown(b.doc()), r#"{"a": [2], "b": {"c": null}}"#);
}

#[test]
fn damaged_documents_do_no_harm() {
    let d = doc(r#"{"a": [1, {"b": "text", "c": [3, 4]}, 5.5], "b": {"b": null}}"#);
    for i in 0..d.len() {
        for change in [1, 16, 32, 128, 255] {
            let mut bad = d.clone();
            bad[i] ^= change;
            for s in [&bad[..], &bad[i..]] {
                let (mut out, mut key) = (vec![], vec![]);
                // Loops cannot happen, as each part is shorter than the whole.
                Doc(s).write(&mut out);
                put_key(&mut key, Doc(s));
                write_mysql(Doc(s), &mut out);
            }
        }
    }
}
