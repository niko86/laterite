//! `laterite::ErrorKind::exit_code` against the binary (#1304).
//!
//! The facade documents its exit code as the one `lat` exits with, so a wrapper
//! binary can exit the same way. Nothing held that: the facade numbered its kinds
//! on a scheme of its own, and every number but one disagreed with `lat`, Python
//! and Node. So each row here causes ONE failure twice, through the facade and
//! through the binary, and asserts the two codes agree. The facade's number is
//! never written down here: if it moves, the binary is what it is compared with.
//!
//! A kind is listed under `no_lat_counterpart` instead when no command line can
//! reach it, with the reason. A new `ErrorKind` needs a row in one or the other.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use laterite::ErrorKind;
use laterite::ags4::{self, MissingTran};

fn scratch() -> PathBuf {
    // One directory per caller: the tests run as threads of one process.
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "lat_exit_codes_{}_{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(dir: &Path, name: &str, body: &str) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, body).unwrap();
    p
}

/// The exit code `lat` gives for `args`. A `None` (killed by a signal) fails the
/// comparison loudly rather than reading as some number.
fn lat<I, S>(args: I) -> Option<i32>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    Command::new(env!("CARGO_BIN_EXE_lat"))
        .args(args)
        .output()
        .expect("spawn lat")
        .status
        .code()
}

/// The facade's failure must be the kind the row is about (or the row would be
/// testing a different kind), and its code must be the binary's.
fn agree(
    what: &str,
    want: ErrorKind,
    facade: Result<impl std::fmt::Debug, laterite::Error>,
    lat_code: Option<i32>,
) {
    let err = facade.expect_err(what);
    assert_eq!(
        err.kind(),
        want,
        "{what}: the facade raised another kind: {err:#}"
    );
    assert_eq!(
        Some(err.exit_code()),
        lat_code,
        "{what}: the facade's {} exits {}, `lat` exits {lat_code:?} for the same failure",
        err.kind_str(),
        err.exit_code(),
    );
}

const CLEAN: &str = concat!(
    "\"GROUP\",\"PROJ\"\r\n",
    "\"HEADING\",\"PROJ_ID\",\"PROJ_NAME\"\r\n",
    "\"UNIT\",\"\",\"\"\r\n",
    "\"TYPE\",\"ID\",\"X\"\r\n",
    "\"DATA\",\"P1\",\"A site\"\r\n",
    "\r\n",
    "\"GROUP\",\"TRAN\"\r\n",
    "\"HEADING\",\"TRAN_ISNO\",\"TRAN_DATE\",\"TRAN_PROD\",\"TRAN_STAT\",\"TRAN_AGS\",\"TRAN_RECV\",\"TRAN_DLIM\",\"TRAN_RCON\"\r\n",
    "\"UNIT\",\"\",\"yyyy-mm-dd\",\"\",\"\",\"\",\"\",\"\",\"\"\r\n",
    "\"TYPE\",\"X\",\"DT\",\"X\",\"X\",\"X\",\"X\",\"X\",\"X\"\r\n",
    "\"DATA\",\"1\",\"2020-08-18\",\"Producer\",\"Draft\",\"4.2\",\"Recipient\",\"|\",\"+\"\r\n",
    "\r\n",
    "\"GROUP\",\"UNIT\"\r\n",
    "\"HEADING\",\"UNIT_UNIT\",\"UNIT_DESC\"\r\n",
    "\"UNIT\",\"\",\"\"\r\n",
    "\"TYPE\",\"X\",\"X\"\r\n",
    "\"DATA\",\"yyyy-mm-dd\",\"year month day\"\r\n",
    "\r\n",
    "\"GROUP\",\"TYPE\"\r\n",
    "\"HEADING\",\"TYPE_TYPE\",\"TYPE_DESC\"\r\n",
    "\"UNIT\",\"\",\"\"\r\n",
    "\"TYPE\",\"X\",\"X\"\r\n",
    "\"DATA\",\"ID\",\"Unique identifier\"\r\n",
    "\"DATA\",\"X\",\"Text\"\r\n",
    "\"DATA\",\"DT\",\"Date and time\"\r\n",
);

/// One delivery of a two-file merge. It carries a TRAN so that refusing a merge
/// with no stamp has a transmission to refuse over.
fn delivery(level_type: &str, level_unit: &str, isno: &str) -> String {
    format!(
        concat!(
            "\"GROUP\",\"PROJ\"\r\n",
            "\"HEADING\",\"PROJ_ID\",\"PROJ_NAME\"\r\n",
            "\"UNIT\",\"\",\"\"\r\n",
            "\"TYPE\",\"ID\",\"X\"\r\n",
            "\"DATA\",\"P1\",\"A site\"\r\n",
            "\"GROUP\",\"LOCA\"\r\n",
            "\"HEADING\",\"LOCA_ID\",\"LOCA_GL\"\r\n",
            "\"UNIT\",\"\",\"{unit}\"\r\n",
            "\"TYPE\",\"ID\",\"{ty}\"\r\n",
            "\"DATA\",\"BH{isno}\",\"12.50\"\r\n",
            "\"GROUP\",\"TRAN\"\r\n",
            "\"HEADING\",\"TRAN_ISNO\",\"TRAN_DATE\",\"TRAN_PROD\",\"TRAN_STAT\",\"TRAN_AGS\",\"TRAN_RECV\"\r\n",
            "\"UNIT\",\"\",\"yyyy-mm-dd\",\"\",\"\",\"\",\"\"\r\n",
            "\"TYPE\",\"X\",\"DT\",\"X\",\"X\",\"X\",\"X\"\r\n",
            "\"DATA\",\"{isno}\",\"2026-08-01\",\"Producer\",\"Draft\",\"4.1.1\",\"Recipient\"\r\n",
        ),
        unit = level_unit,
        ty = level_type,
        isno = isno,
    )
}

#[test]
fn io_a_missing_file() {
    let dir = scratch();
    let missing = dir.join("missing.ags");
    agree(
        "a missing file",
        ErrorKind::Io,
        ags4::validate(&missing).run(),
        lat(["validate".as_ref(), missing.as_os_str()]),
    );
}

#[test]
fn not_ags4_a_file_with_no_group_rows() {
    let dir = scratch();
    let f = write(&dir, "garbage.ags", "hello\nnot an AGS4 file\n");
    agree(
        "no GROUP rows",
        ErrorKind::NotAgs4,
        ags4::validate(&f).run(),
        lat(["validate".as_ref(), f.as_os_str()]),
    );
}

#[test]
fn bad_dictionary_an_edition_that_does_not_exist() {
    let dir = scratch();
    let f = write(&dir, "clean.ags", CLEAN);
    agree(
        "edition 9.9",
        ErrorKind::BadDictionary,
        ags4::validate(&f).edition("9.9").run(),
        lat(["validate", "--dict-version", "9.9", f.to_str().unwrap()]),
    );
}

/// A dictionary the call cannot use is the caller's argument, so `certify` answers
/// it as `validate` does (5), not as a file the mint declines to certify (1) —
/// the wheel's and the Node `lat` gave 1 and 6 until #1389.
#[test]
fn bad_dictionary_a_dictionary_certify_cannot_use() {
    let dir = scratch();
    let clean = write(&dir, "clean.ags", CLEAN);
    let unparseable = write(&dir, "bad.json", "this is not a dictionary\n");
    let not_utf8 = dir.join("not_utf8.ags");
    std::fs::write(
        &not_utf8,
        b"\"GROUP\",\"DICT\"\r\n\"HEADING\",\"DICT_DESC\"\r\n\"DATA\",\"\xB0\"\r\n",
    )
    .unwrap();
    // Valid AGS4, but no DICT group.
    let not_a_dictionary = clean.clone();
    for (what, dict) in [
        ("unparseable", &unparseable),
        ("not UTF-8", &not_utf8),
        ("not a dictionary", &not_a_dictionary),
    ] {
        let out = dir.join("o.ags.idx");
        agree(
            &format!("a dictionary that is {what}, certified"),
            ErrorKind::BadDictionary,
            ags4::read(&clean)
                .run()
                .expect("reads")
                .certify()
                .dictionary(dict)
                .to_bytes(),
            lat([
                "certify".as_ref(),
                clean.as_os_str(),
                "--dict".as_ref(),
                dict.as_os_str(),
                "--out".as_ref(),
                out.as_os_str(),
            ]),
        );
        assert!(!out.exists(), "{what}: a refused certify wrote {out:?}");
    }
}

/// AGS3 is a known edition this build refuses, not a request for one that does
/// not exist, and `lat` tells the two apart: 4 here, 5 for `9.9` above. It was
/// folded into `BadDictionary` until #1304, so it could only ever match one.
#[test]
fn unsupported_edition_an_ags3_declaration() {
    let dir = scratch();
    let f = write(&dir, "ags3.ags", &CLEAN.replace("\"4.2\"", "\"3.1\""));
    agree(
        "TRAN_AGS 3.1, validated",
        ErrorKind::UnsupportedEdition,
        ags4::validate(&f).run(),
        lat(["validate".as_ref(), f.as_os_str()]),
    );
    // Certifying reaches the same refusal through the mint, which named it
    // `Other` until #1304 rather than reading the validator's own kind.
    let doc = ags4::read(&f).run().expect("an AGS4-shaped file reads");
    agree(
        "TRAN_AGS 3.1, certified",
        ErrorKind::UnsupportedEdition,
        doc.certify().to_bytes(),
        lat(["certify".as_ref(), f.as_os_str()]),
    );
}

#[test]
fn invalid_argument_an_encoding_label_nothing_recognises() {
    let dir = scratch();
    let f = write(&dir, "clean.ags", CLEAN);
    agree(
        "encoding `bogus`",
        ErrorKind::InvalidArgument,
        ags4::validate(&f).encoding("bogus").run(),
        lat(["validate", "--encoding", "bogus", f.to_str().unwrap()]),
    );
}

#[test]
fn type_conflict_two_files_type_one_heading_differently() {
    let dir = scratch();
    let a = write(&dir, "a.ags", &delivery("X", "m", "1"));
    let b = write(&dir, "b.ags", &delivery("2DP", "m", "2"));
    let out = dir.join("m.ags");
    agree(
        "LOCA_GL typed X and 2DP",
        ErrorKind::TypeConflict,
        ags4::merge([&a, &b]).run(),
        lat([
            "merge".as_ref(),
            a.as_os_str(),
            b.as_os_str(),
            "--out".as_ref(),
            out.as_os_str(),
        ]),
    );
}

#[test]
fn unit_conflict_two_files_give_one_heading_different_units() {
    let dir = scratch();
    let a = write(&dir, "a.ags", &delivery("2DP", "ft", "1"));
    let b = write(&dir, "b.ags", &delivery("2DP", "m", "2"));
    let out = dir.join("m.ags");
    agree(
        "LOCA_GL in ft and m",
        ErrorKind::UnitConflict,
        ags4::merge([&a, &b]).run(),
        lat([
            "merge".as_ref(),
            a.as_os_str(),
            b.as_os_str(),
            "--out".as_ref(),
            out.as_os_str(),
        ]),
    );
}

#[test]
fn missing_tran_a_refused_merge_with_no_stamp() {
    let dir = scratch();
    let a = write(&dir, "a.ags", &delivery("2DP", "m", "1"));
    let b = write(&dir, "b.ags", &delivery("2DP", "m", "2"));
    let out = dir.join("m.ags");
    agree(
        "no stamp, refuse asked for",
        ErrorKind::MissingTran,
        ags4::merge([&a, &b])
            .on_missing_tran(MissingTran::Refuse)
            .run(),
        lat([
            "merge".as_ref(),
            a.as_os_str(),
            b.as_os_str(),
            "--out".as_ref(),
            out.as_os_str(),
            "--on-missing-tran".as_ref(),
            "error".as_ref(),
        ]),
    );
}

/// A code rewrite that would fold two samples into one KEY. The facade took
/// `Other` until #1361; the code matched, the kind did not.
#[test]
fn key_collision_a_code_rewrite_that_folds_two_rows() {
    let delivery = |code: &str| {
        format!(
            "\"GROUP\",\"ABBR\"\r\n\"HEADING\",\"ABBR_HDNG\",\"ABBR_CODE\",\"ABBR_DESC\"\r\n\
             \"UNIT\",\"\",\"\",\"\"\r\n\"TYPE\",\"X\",\"X\",\"X\"\r\n\
             \"DATA\",\"SAMP_TYPE\",\"{code}\",\"d\"\r\n\r\n\
             \"GROUP\",\"SAMP\"\r\n\
             \"HEADING\",\"LOCA_ID\",\"SAMP_TOP\",\"SAMP_REF\",\"SAMP_TYPE\",\"SAMP_ID\"\r\n\
             \"UNIT\",\"\",\"m\",\"\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"2DP\",\"X\",\"PA\",\"ID\"\r\n\
             \"DATA\",\"BH1\",\"1.50\",\"1\",\"{code}\",\"S1\"\r\n"
        )
    };
    let dir = scratch();
    let a = write(&dir, "a.ags", &delivery("u"));
    let b = write(&dir, "b.ags", &delivery("U"));
    let out = dir.join("m.ags");
    agree(
        "SAMP_TYPE u and U rewritten to one code",
        ErrorKind::KeyCollision,
        ags4::merge([&a, &b])
            .on_code_case(ags4::CodeCase::Standard)
            .run(),
        lat([
            "merge".as_ref(),
            a.as_os_str(),
            b.as_os_str(),
            "--out".as_ref(),
            out.as_os_str(),
            "--on-code-case".as_ref(),
            "standard".as_ref(),
        ]),
    );
}

/// A file whose `LOCA` repeats a heading (AGS4 Rule 7). It parses; it is refused
/// because two columns would share one name.
const REPEATED_HEADING: &str = concat!(
    "\"GROUP\",\"PROJ\"\r\n",
    "\"HEADING\",\"PROJ_ID\",\"PROJ_NAME\"\r\n",
    "\"UNIT\",\"\",\"\"\r\n",
    "\"TYPE\",\"ID\",\"X\"\r\n",
    "\"DATA\",\"P1\",\"A site\"\r\n",
    "\"GROUP\",\"LOCA\"\r\n",
    "\"HEADING\",\"LOCA_ID\",\"LOCA_ID\"\r\n",
    "\"UNIT\",\"\",\"\"\r\n",
    "\"TYPE\",\"ID\",\"ID\"\r\n",
    "\"DATA\",\"BH01\",\"BH02\"\r\n",
);

/// A file whose `PROJ_NAME` lost its quotes, so its comma split one value into
/// two fields and the row is wider than its headings (AGS4 Rules 4/5).
const EXCESS_FIELDS: &str = concat!(
    "\"GROUP\",\"PROJ\"\r\n",
    "\"HEADING\",\"PROJ_ID\",\"PROJ_NAME\"\r\n",
    "\"UNIT\",\"\",\"\"\r\n",
    "\"TYPE\",\"ID\",\"X\"\r\n",
    "\"DATA\",\"P1\",A site, north\r\n",
);

/// Every door the facade reads a file through, each run over `f` with `group`
/// as the one asked for where a door can name one. They share one codec, so a
/// refusal must leave all of them as the same kind and code.
fn read_doors(
    f: &Path,
    group: &str,
) -> Vec<(&'static str, Result<ags4::Document, laterite::Error>)> {
    let bytes = std::fs::read(f).unwrap();
    let text = String::from_utf8(bytes.clone()).unwrap();
    vec![
        ("read", ags4::read(f).run()),
        ("read_bytes", ags4::read_bytes(bytes.clone()).run()),
        ("read_str", ags4::read_str(text).run()),
        (
            "read_reader",
            ags4::read_reader(bytes.as_slice()).and_then(ags4::Read::run),
        ),
        ("read + only", ags4::read(f).only([group]).run()),
    ]
}

/// `lat read` exits 6 for a group that repeats a heading, when it is the group
/// asked for. The facade took `NotAgs4`, so 4, until #1344. A whole read sets
/// the group aside and its `refusal` is the error (#1441); `only` naming it
/// refuses the read.
#[test]
fn other_a_group_that_repeats_a_heading() {
    let dir = scratch();
    let f = write(&dir, "repeated.ags", REPEATED_HEADING);
    let lat_code = lat(["read".as_ref(), f.as_os_str(), "LOCA".as_ref()]);
    for (door, facade) in read_doors(&f, "LOCA") {
        let asked = facade.and_then(|doc| doc.refusal("LOCA").map_or(Ok(doc), Err));
        agree(
            &format!("LOCA_ID twice, through {door}"),
            ErrorKind::Other,
            asked,
            lat_code,
        );
    }
}

/// `lat read` exits 6 for a DATA row wider than its headings. The facade took
/// `NotAgs4`, so 4, until #1344.
#[test]
fn other_a_row_wider_than_its_headings() {
    let dir = scratch();
    let f = write(&dir, "excess.ags", EXCESS_FIELDS);
    let lat_code = lat(["read".as_ref(), f.as_os_str(), "PROJ".as_ref()]);
    for (door, facade) in read_doors(&f, "PROJ") {
        agree(
            &format!("three fields under two headings, through {door}"),
            ErrorKind::Other,
            facade,
            lat_code,
        );
    }
}

/// An empty file holds no GROUP row. `validate` refused it on every surface
/// while `lat read` and the facade's read handed back no groups (#1376).
#[test]
fn not_ags4_an_empty_file_read() {
    let dir = scratch();
    let f = write(&dir, "empty.ags", "");
    for args in [
        vec!["read"],
        vec!["read", "--json"],
        vec!["read", "--encoding", "windows-1252"],
    ] {
        let mut argv: Vec<&std::ffi::OsStr> = args.iter().map(std::ffi::OsStr::new).collect();
        argv.push(f.as_os_str());
        for (door, facade) in read_doors(&f, "PROJ") {
            agree(
                &format!("an empty file, `lat {args:?}` and {door}"),
                ErrorKind::NotAgs4,
                facade,
                lat(&argv),
            );
        }
    }
}

/// A file in AGS3's own syntax: `lat validate` exits 4 for it, `lat read` exited
/// 6 (#1374) and the facade's read called it `NotAgs4` (#1373).
const AGS3_SYNTAX: &str = concat!(
    "\"**PROJ\"\r\n",
    "\"*PROJ_ID\",\"*PROJ_NAME\"\r\n",
    "\"<UNITS>\",\"\"\r\n",
    "\"P1\",\"An AGS3 file\"\r\n",
);

#[test]
fn unsupported_edition_an_ags3_file_read() {
    let dir = scratch();
    let f = write(&dir, "ags3.ags", AGS3_SYNTAX);
    let lat_code = lat(["read".as_ref(), f.as_os_str()]);
    assert_eq!(lat_code, lat(["validate".as_ref(), f.as_os_str()]));
    for (door, facade) in read_doors(&f, "PROJ") {
        agree(
            &format!("AGS3 syntax, through {door}"),
            ErrorKind::UnsupportedEdition,
            facade,
            lat_code,
        );
    }
}

/// Bytes that are not UTF-8: the facade's read refused them as `NotAgs4`, exit
/// 4, and `lat read` exited 6 (#1374).
#[test]
fn not_ags4_bytes_that_are_not_utf8_read() {
    let dir = scratch();
    let f = dir.join("latin1.ags");
    let mut bytes = CLEAN.as_bytes().to_vec();
    bytes.extend_from_slice(b"\"DATA\",\"P2\",\"caf\xe9\"\r\n");
    std::fs::write(&f, &bytes).unwrap();
    for args in [vec!["read"], vec!["read", "PROJ"]] {
        let mut argv: Vec<&std::ffi::OsStr> = args.iter().map(std::ffi::OsStr::new).collect();
        argv.insert(1, f.as_os_str());
        agree(
            &format!("a byte that is not UTF-8, `lat {args:?}`"),
            ErrorKind::NotAgs4,
            ags4::read(&f).run(),
            lat(&argv),
        );
    }
    agree(
        "a byte that is not UTF-8, read_bytes",
        ErrorKind::NotAgs4,
        ags4::read_bytes(bytes).run(),
        lat(["read".as_ref(), f.as_os_str()]),
    );
    // Naming utf-8 chooses the decoding it already had; it does not license
    // replacing the byte (#1377). Before, both doors read on with U+FFFD.
    agree(
        "a byte that is not UTF-8, `lat read --encoding utf-8`",
        ErrorKind::NotAgs4,
        ags4::read(&f).encoding("utf-8").run(),
        lat([
            "read".as_ref(),
            f.as_os_str(),
            "--encoding".as_ref(),
            "utf-8".as_ref(),
        ]),
    );
}

/// A file that validates under the encoding it names, but whose bytes are not
/// UTF-8, cannot be indexed, so it cannot be certified: 4 from both, where the
/// facade said 6 (#1417).
#[test]
fn not_ags4_bytes_that_are_not_utf8_certified() {
    let dir = scratch();
    let f = dir.join("latin1.ags");
    // The project name spelt with a windows-1252 `é`, so the file stays clean.
    let (head, tail) = CLEAN.split_once("A site").unwrap();
    let bytes = [head.as_bytes(), b"caf\xe9", tail.as_bytes()].concat();
    std::fs::write(&f, &bytes).unwrap();
    let doc = ags4::read(&f)
        .encoding("windows-1252")
        .run()
        .expect("windows-1252 decodes every byte");
    agree(
        "a byte that is not UTF-8, certified under its encoding",
        ErrorKind::NotAgs4,
        doc.certify().to_bytes(),
        lat([
            "certify".as_ref(),
            f.as_os_str(),
            "--encoding".as_ref(),
            "windows-1252".as_ref(),
            "--out".as_ref(),
            dir.join("latin1.ags.idx").as_os_str(),
        ]),
    );
}

/// A custom dictionary holding a byte that is not UTF-8 was read as U+FFFD,
/// and the file judged against a definition it never held (#1385). `--dict`
/// refuses it as a bad dictionary, exit 5, `--encoding utf-8` or not, and the
/// call's `--encoding` reads it once it names the encoding that decodes it.
#[test]
fn a_dictionary_that_is_not_utf8_is_refused_unless_its_encoding_is_named() {
    let dir = scratch();
    let clean = write(&dir, "clean.ags", CLEAN);
    let dict = dir.join("cp1252.dict.ags");
    std::fs::write(
        &dict,
        b"\"GROUP\",\"DICT\"\r\n\
\"HEADING\",\"DICT_TYPE\",\"DICT_GRP\",\"DICT_HDNG\",\"DICT_STAT\",\"DICT_DTYP\",\"DICT_UNIT\",\"DICT_DESC\",\"DICT_PGRP\"\r\n\
\"UNIT\",\"\",\"\",\"\",\"\",\"\",\"\",\"\",\"\"\r\n\
\"TYPE\",\"X\",\"X\",\"X\",\"X\",\"X\",\"X\",\"X\",\"X\"\r\n\
\"DATA\",\"GROUP\",\"XTRA\",\"\",\"\",\"\",\"\",\"Bespoke\",\"PROJ\"\r\n\
\"DATA\",\"HEADING\",\"XTRA\",\"PROJ_ID\",\"KEY\",\"ID\",\"\",\"\",\"\"\r\n\
\"DATA\",\"HEADING\",\"XTRA\",\"XTRA_VAL\",\"OTHER\",\"X\",\"\",\"Angle (\xB0)\",\"\"\r\n",
    )
    .unwrap();
    for flags in [&[][..], &["--encoding", "utf-8"][..]] {
        let mut argv = vec!["validate".as_ref(), clean.as_os_str(), "--dict".as_ref()];
        argv.push(dict.as_os_str());
        argv.extend(flags.iter().map(std::ffi::OsStr::new));
        let mut facade = ags4::validate(&clean).dictionary(&dict);
        if !flags.is_empty() {
            facade = facade.encoding("utf-8");
        }
        agree(
            &format!("a dictionary that is not UTF-8, {flags:?}"),
            ErrorKind::BadDictionary,
            facade.run(),
            lat(argv),
        );
    }
    let named = ags4::validate(&clean)
        .dictionary(&dict)
        .encoding("windows-1252")
        .run();
    assert!(named.is_ok(), "{named:?}");
    assert_eq!(
        lat([
            "validate".as_ref(),
            clean.as_os_str(),
            "--dict".as_ref(),
            dict.as_os_str(),
            "--encoding".as_ref(),
            "windows-1252".as_ref(),
        ]),
        Some(0)
    );
}

/// `lat fix`, `lat diff` and `lat merge` read bytes that are not UTF-8 as
/// U+FFFD and wrote it into their output (#1382). Each exits 4 as `lat read`
/// does, `--encoding utf-8` or not, stdin included, and nothing is written.
#[test]
fn not_ags4_bytes_that_are_not_utf8_fixed_diffed_and_merged() {
    let dir = scratch();
    let clean = write(&dir, "clean.ags", CLEAN);
    let bad = dir.join("latin1.ags");
    let mut bytes = CLEAN.as_bytes().to_vec();
    bytes.extend_from_slice(b"\"DATA\",\"P2\",\"caf\xe9\"\r\n");
    std::fs::write(&bad, &bytes).unwrap();
    let out = dir.join("out.ags");
    for flags in [&[][..], &["--encoding", "utf-8"][..]] {
        let with = |verb: &[&std::ffi::OsStr]| {
            let mut argv = verb.to_vec();
            argv.extend(flags.iter().map(std::ffi::OsStr::new));
            lat(argv)
        };
        let (b, c, o) = (bad.as_os_str(), clean.as_os_str(), out.as_os_str());
        for (verb, facade, code) in [
            (
                "fix",
                ags4::fix(&bad).run().map(|_| ()),
                with(&["fix".as_ref(), b, "--fix-out".as_ref(), o]),
            ),
            (
                "diff",
                ags4::diff(&clean, &bad).run().map(|_| ()),
                with(&["diff".as_ref(), c, b]),
            ),
            (
                "merge",
                ags4::merge([&clean, &bad]).run().map(|_| ()),
                with(&["merge".as_ref(), c, b, "--out".as_ref(), o]),
            ),
        ] {
            agree(
                &format!("a byte that is not UTF-8, `lat {verb}` {flags:?}"),
                ErrorKind::NotAgs4,
                facade,
                code,
            );
            assert!(!out.exists(), "{verb} {flags:?}: nothing is written");
        }
    }
    // Stdin is a file like any other to `lat fix`.
    let mut child = Command::new(env!("CARGO_BIN_EXE_lat"))
        .args([
            "fix".as_ref(),
            "-".as_ref(),
            "--fix-out".as_ref(),
            out.as_os_str(),
        ])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn lat");
    std::io::Write::write_all(&mut child.stdin.take().unwrap(), &bytes).unwrap();
    assert_eq!(child.wait().unwrap().code(), Some(4), "`lat fix -`");
    assert!(!out.exists(), "`lat fix -`: nothing is written");
    // Named, the encoding that decodes the byte reads it.
    assert_eq!(
        lat([
            "merge".as_ref(),
            clean.as_os_str(),
            bad.as_os_str(),
            "--out".as_ref(),
            out.as_os_str(),
            "--encoding".as_ref(),
            "windows-1252".as_ref(),
        ]),
        Some(0)
    );
    let merged = std::fs::read_to_string(&out).expect("merged is UTF-8");
    assert!(merged.contains("caf\u{e9}"), "{merged}");
}

/// An export reads through the same codec, so a file that is not AGS4 to read
/// at all is refused as `read` refuses it: `lat excel` exited 6 (#1374).
#[cfg(feature = "excel")]
#[test]
fn an_export_of_a_file_that_is_not_ags4() {
    let dir = scratch();
    for (what, body, want) in [
        ("an empty file", "", ErrorKind::NotAgs4),
        ("AGS3 syntax", AGS3_SYNTAX, ErrorKind::UnsupportedEdition),
    ] {
        let f = write(&dir, "unreadable.ags", body);
        let out = dir.join("unreadable.xlsx");
        agree(
            &format!("{what}, exported"),
            want,
            ags4::to_excel(&f).run(),
            lat(["excel".as_ref(), f.as_os_str(), out.as_os_str()]),
        );
        assert!(!out.exists(), "{what}: nothing is written");
    }
    let f = dir.join("latin1.ags");
    std::fs::write(
        &f,
        b"\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\"\r\n\"DATA\",\"\xe9\"\r\n",
    )
    .unwrap();
    let out = dir.join("latin1.xlsx");
    agree(
        "a byte that is not UTF-8, exported",
        ErrorKind::NotAgs4,
        ags4::to_excel(&f).run(),
        lat(["excel".as_ref(), f.as_os_str(), out.as_os_str()]),
    );
    // Naming utf-8 does not license replacing the byte either (#1377).
    agree(
        "a byte that is not UTF-8, exported --encoding utf-8",
        ErrorKind::NotAgs4,
        ags4::to_excel(&f).encoding("utf-8").run(),
        lat([
            "excel".as_ref(),
            f.as_os_str(),
            out.as_os_str(),
            "--encoding".as_ref(),
            "utf-8".as_ref(),
        ]),
    );
    assert!(!out.exists(), "nothing is written");
}

/// The XLSX export reads through the same codec, so it refuses both files as
/// `read` does, and `lat excel` exits as `lat read` does.
#[cfg(feature = "excel")]
#[test]
fn other_an_export_of_a_file_that_cannot_be_read() {
    let dir = scratch();
    for (what, body) in [
        ("LOCA_ID twice", REPEATED_HEADING),
        ("three fields under two headings", EXCESS_FIELDS),
    ] {
        let f = write(&dir, "refused.ags", body);
        let out = dir.join("refused.xlsx");
        agree(
            &format!("{what}, exported"),
            ErrorKind::Other,
            ags4::to_excel(&f).run(),
            lat(["excel".as_ref(), f.as_os_str(), out.as_os_str()]),
        );
    }
}

/// `Other` is the engine refusals the facade does not classify. A corrupt
/// transport envelope is one, and the one `lat` can be pointed at.
#[cfg(feature = "transport")]
#[test]
fn other_bytes_that_are_not_a_zstd_frame() {
    let dir = scratch();
    let f = write(&dir, "not.zst", "not compressed at all");
    let out = dir.join("out.ags");
    agree(
        "unpack of plain bytes",
        ErrorKind::Other,
        laterite::transport::unpack(&f, &out),
        lat(["unpack".as_ref(), f.as_os_str(), out.as_os_str()]),
    );
}

/// The kinds no command line reaches, and the number each takes from the
/// documented scheme the other surfaces share (3 not found/io, 4 not AGS4 or an
/// unsupported edition, 5 bad dictionary or arguments, 6 schema and other).
///
/// Asserted against an engine where one exists, so these too are compared with
/// something rather than restated.
#[test]
fn no_lat_counterpart() {
    use laterite_ags4_validator::ValidatorError;

    // `lat` always validates a path, so it can always look beside the file. The
    // facade refuses the question on bytes; the code is the validator's, which
    // is what `lat` exits with for every validator refusal it does meet.
    let err = ags4::validate_bytes(CLEAN.as_bytes())
        .check_files(true)
        .run()
        .expect_err("check_files on bytes");
    assert_eq!(err.kind(), ErrorKind::WorldCheckRequiresSource);
    assert_eq!(
        err.exit_code(),
        ValidatorError::WorldCheckRequiresSource.exit_code()
    );

    // `lat validate --index` takes a certificate as a hint: a stale one prints a
    // note and the full check runs, as the facade's `index` doors do. Nothing
    // in either raises a stale certificate today; the kind exists for the
    // surfaces that do (Python and Node, where naming one asserts it), and takes
    // their code.
    assert_eq!(ErrorKind::StaleCertificate.exit_code(), 4);

    // `lat merge` exits 6 when its emitter refuses, but no flag puts the merge
    // emitter in a mode that refuses (the facade's `WriteMode::Strict` does).
    let err = ags4::merge_bytes([delivery("2DP", "m", "1"), delivery("2DP", "m", "2")])
        .mode(ags4::WriteMode::Strict)
        .run()
        .expect_err("strict refuses inputs with no TRAN/UNIT/TYPE catalogue");
    assert_eq!(err.kind(), ErrorKind::Emit);
    assert_eq!(err.exit_code(), 6);

    // `lat` has no typed read, and no other command refuses a file for lacking
    // a PROJ row. The kind belongs to the typed read on the other surfaces
    // (#1443), and takes the schema-level code they give it.
    assert_eq!(ErrorKind::NoProj.exit_code(), 6);
}
