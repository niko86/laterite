//! `lat census --json` — dump this binary's own parser, **reflected**.
//!
//! The surface census (see `surface-census.json` + `tools/gen_census.py`) needs one
//! **authority** for every closed table the toolchain hand-copies across surfaces —
//! the CLI verbs, each verb's flags, and each flag's value enum. This is it.
//!
//! The load-bearing property is that **nothing here is a list**. Every name comes
//! from clap's introspection of the *same* [`Cli`] struct that parses the real
//! command line, so the census cannot drift from the tool. A second hand-written
//! table is exactly the failure this whole gate exists to catch: `lat merge` shipped
//! in the binary (laterite-dev#494) and never reached the uvx or npx launchers, and no gate saw
//! it — because every gate we had compared *knob names against another hand-list*,
//! and both hand-lists were equally wrong.
//!
//! Hidden from `--help`: this is a machine door for the census generator, not a user
//! command. It stays in the shipped binary rather than behind a feature flag because
//! the census must be able to interrogate the **released** CLI, not a test build.

use clap::CommandFactory;
use serde_json::{Value, json};

use crate::cli::Cli;

/// The census schema version — the set of TABLES a dump carries.
///
/// 1: `verbs`. 2: + `editions` / `fallback_edition`. 3: + `encodings`.
/// 4: per-verb `args` are now DIFFED (npx grew a per-verb flag table to report).
/// 6: + `engine` — not a table, but bumped for the same reason one is: a launcher
///    built before the field existed answers with it MISSING, and a missing engine
///    is indistinguishable from a launcher that has nothing to hide. Without the
///    bump a stale launcher would quietly opt itself out of the identity check.
/// 7: + `stdin_verbs` — the verbs that read stdin as `-` (#1310).
/// 8: + each argument's `value_name`, the name its value is shown with (#1442).
///
/// `tools/gen_census.py` pins a minimum and refuses anything older, so a launcher
/// built before a table existed fails loudly instead of reporting that table empty.
/// All three launchers declare this; they must agree.
pub const CENSUS_VERSION: u32 = 8;

/// The encoding labels the census resolves on every surface.
///
/// The accepted set is not enumerable — every WHATWG label goes through
/// `Encoding::for_label` — so the census compares RESOLUTIONS of a fixed probe list
/// instead: each launcher reports what *it* turns each label into, and the three
/// must agree.
///
/// Every entry earns its place:
///   * `latin-1` — hyphenated; WHATWG does not know it, the leaf does.
///   * `latin9` / `latin-9` — the two labels that ONLY the `lat` binary's private
///     table accepted, while the Python library rejected them. The whole reason this
///     table exists.
///   * `iso-8859-15` / `l9` — the same encoding by labels WHATWG *does* know, so a
///     surface that special-cases the aliases but drops the standard ones is caught.
///   * `shift_jis` — a WHATWG label we never special-case; proves `for_label` is
///     still reached rather than a hand-list having replaced it.
///   * `cp1252x` — **a typo, and it must resolve to NOTHING on every surface.** This
///     is the policy pin. Node used to answer `UTF-8` here (a silent fallback), so a
///     caller who fat-fingered a label got the wrong text and a clean bill of health.
pub const ENCODING_PROBES: &[&str] = &[
    "utf-8",
    "utf8",
    "cp1252",
    "windows-1252",
    "latin1",
    "latin-1",
    "iso-8859-1",
    "iso-8859-15",
    "latin9",
    "latin-9",
    "l9",
    "shift_jis",
    "cp1252x",
];

/// Each probe label → what THIS launcher resolves it to (`null` = refused).
///
/// Routed through the CLI's own `resolve_encoding`, NOT the parse leaf directly.
/// That is deliberate: the leaf was always right, and the bug lived in the thin
/// wrappers above it. A census that asked the leaf would agree with itself and see
/// nothing.
fn encodings_json() -> Value {
    let mut m = serde_json::Map::new();
    for label in ENCODING_PROBES {
        let resolved = super::common::resolve_encoding(label).map(encoding_rs::Encoding::name);
        m.insert((*label).to_string(), json!(resolved));
    }
    Value::Object(m)
}

/// Every kind of clap error this parser refuses a command line with, each with
/// a command line that raises it (#1442).
///
/// The content gate (`tools/xcheck/check_cli_content.py`) reads the kinds from
/// the census and needs a case, or a row of the register of differences, for
/// each. A kind left off this list is a class of refusal no launcher is held
/// to, so `every_kind_the_parser_can_raise_is_listed` reflects the parser and
/// fails when a declaration that raises a kind is not matched here; each
/// witness is run, so a kind listed is one the parser raises. Help and the
/// version are not refusals: they exit 0.
pub const CLAP_REFUSALS: &[(&str, &[&str])] = &[
    (
        "ArgumentConflict",
        &["lat", "validate", "f", "--json", "--ndjson"],
    ),
    (
        "InvalidValue",
        &[
            "lat",
            "merge",
            "a",
            "b",
            "--out",
            "o",
            "--on-type-clash",
            "x",
        ],
    ),
    (
        "ValueValidation",
        &["lat", "pack", "f", "o", "--level", "x"],
    ),
    ("UnknownArgument", &["lat", "validate", "f", "--bogus"]),
    ("MissingRequiredArgument", &["lat", "validate"]),
    ("TooFewValues", &["lat", "merge", "a", "--out", "o"]),
    ("TooManyValues", &["lat", "read", "f", "--json=1"]),
    ("MissingSubcommand", &["lat", "--quiet"]),
    ("DisplayHelpOnMissingArgumentOrSubcommand", &["lat"]),
];

/// The refusals the content gate holds the launchers to: every sentence `lat`
/// words itself, as `hostopts`' template with each changing part in braces,
/// and every clap error kind in [`CLAP_REFUSALS`]. Only the binary reports it.
fn refusals_json() -> Value {
    let sentences: serde_json::Map<String, Value> = laterite_ags4_hostopts::Refusal::ALL
        .iter()
        .map(|r| (r.id().to_string(), json!(r.to_string())))
        .collect();
    let clap: Vec<&str> = CLAP_REFUSALS.iter().map(|(kind, _)| *kind).collect();
    json!({ "sentences": sentences, "clap": clap })
}

/// Clap's own view of one argument: its long name, whether it takes a value, and
/// the closed value-set if it has one (`--on-type-clash <error|promote|…>`).
/// Positionals have no long name and are reported by their value name instead, so a
/// launcher that forgets to accept an argument is still visible to the diff.
fn arg_json(a: &clap::Arg) -> Option<Value> {
    let name = match a.get_long() {
        Some(long) => format!("--{long}"),
        // A positional. Report it as <NAME> so the census can still compare arity.
        None if a.is_positional() => format!("<{}>", a.get_id()),
        None => return None, // short-only (there are none today) — nothing to diff.
    };
    let values: Vec<String> = a
        .get_possible_values()
        .iter()
        .map(|p| p.get_name().to_string())
        .collect();
    // Ask the ACTION, not `get_num_args()`. Arity is `None` unless a `num_args` was
    // set explicitly — clap infers it from the action — so asking the arity reported
    // `takes_value: false` for `--dict-version`, a flag that plainly takes one. The
    // other launchers must know which flags eat the next token to parse at all, so a
    // wrong answer here is not a cosmetic blemish: it is the column they are diffed
    // against.
    let takes_value = matches!(
        a.get_action(),
        clap::ArgAction::Set | clap::ArgAction::Append
    );
    // The name a valued flag's value is shown with (`--out <PATH>`), which clap
    // reads from `hostopts`' table. The other launchers read the same table,
    // and this is the column they are held to it by.
    let value_name = (takes_value && a.get_long().is_some())
        .then(|| {
            a.get_value_names()
                .and_then(|n| n.first())
                .map(ToString::to_string)
        })
        .flatten();
    Some(json!({
        "name": name,
        "takes_value": takes_value,
        "value_name": value_name,
        "required": a.is_required_set(),
        // Only present when clap enforces a closed set — the census diffs these
        // against the other launchers, which is how a stale value enum surfaces.
        "values": values,
    }))
}

/// The parser, as JSON: `{surface, verbs: [{verb, args: [...]}], global_args: [...]}`.
/// Shape is shared with `laterite._cli.census()` and `cli.ts census()`, so
/// `tools/gen_census.py` can diff the three without per-surface special-casing.
pub fn census_json() -> Value {
    let cmd = Cli::command();

    let verbs: Vec<Value> = cmd
        .get_subcommands()
        // `help` is clap's own, not ours — it is not a door the launchers must mirror.
        .filter(|s| s.get_name() != "help")
        .map(|s| {
            let mut args: Vec<Value> = s.get_arguments().filter_map(arg_json).collect();
            args.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
            json!({ "verb": s.get_name(), "args": args })
        })
        .collect();

    let mut global: Vec<Value> = cmd.get_arguments().filter_map(arg_json).collect();
    global.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));

    json!({
        // Bump whenever a TABLE is added. The generator refuses an older dump rather
        // than reading its missing tables as empty — a stale-but-answering launcher
        // reporting `editions: []` looks exactly like "no drift", which would be a
        // gate that disarms itself. (Found the hard way: a release `lat` built one
        // commit earlier answered `census` fine and reported no editions at all.)
        "census_version": CENSUS_VERSION,
        "surface": "cli-native",
        "authority": true,
        // The identity of the ENGINE this launcher carries, not a table — the
        // validator's build-time digest over every rule source, the dictionary and
        // the rules catalogue. It rides in the census because the census is already
        // the one machine door all three launchers implement; a second door would be
        // a second thing to keep in step, which is the failure this file exists to
        // catch.
        //
        // Deliberately NOT part of the snapshot (`shape()` in `tools/gen_census.py`
        // picks its tables by name and does not pick this one). A fingerprint moves
        // whenever a rule is edited, so recording it in `surface-census.json` would
        // churn a checked-in file on every rule change while saying nothing about
        // the surfaces — the census answers "what can this launcher do", and this
        // answers "which rules is it running". The comparison that needs it is
        // `laterite-ags4-xcheck`, which asks the built launchers at run time.
        "engine": laterite_ags4_validator::ENGINE_FINGERPRINT,
        "verbs": verbs,
        "global_args": global,
        // The USER-FACING list — what README-cli.md documents and what the other two
        // launchers are expected to implement. Deliberately excludes hidden machine
        // doors (`census`), which is why it is not simply `verbs`. Pinned equal to
        // clap's visible verbs by `subcommands_const_is_faithful`.
        "documented_verbs": crate::cli::SUBCOMMANDS,
        // The bundled dictionary editions, from the GENERATED `DictVersion::ALL`.
        // The second census table: every launcher must accept exactly this set for
        // `--dict-version`. It used to be hand-copied about nine times across the
        // tree — and this binary's own copy was the worst of them, because the
        // rejection MESSAGE was generated from this list while the match arms that
        // did the accepting were not. A new edition would have shipped a CLI that
        // rejects `4.3` with a message advertising `4.3`.
        "editions": laterite_ags4_validator::dict::DictVersion::ALL
            .iter().map(|v| v.as_str()).collect::<Vec<_>>(),
        "fallback_edition": laterite_ags4_validator::dict::FALLBACK.as_str(),
        // The third table: what each launcher makes of an encoding label. A `null`
        // for `cp1252x` is the POLICY PIN — an unknown label must be refused, never
        // quietly decoded as UTF-8.
        "encodings": encodings_json(),
        // The fourth table: the verbs that read stdin when given `-`. The list
        // the binary refuses `-` by on every other verb, so it is what decides.
        "stdin_verbs": crate::cli::STDIN_VERBS,
        // Not a table the launchers are diffed on, so the other two do not
        // report it and `shape()` does not pick it: the refusal classes the
        // content gate needs a case or a register row for (#1442).
        "refusals": refusals_json(),
    })
}

pub fn run() -> ! {
    println!(
        "{}",
        serde_json::to_string_pretty(&census_json()).unwrap_or_default()
    );
    std::process::exit(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The authority's census names the engine it is LINKED against.
    ///
    /// This is the reference the two other launchers are held to by
    /// `laterite-ags4-xcheck`, so a hard-coded digest here would not merely be
    /// wrong — it would be the value everything else is measured with. Comparing
    /// against the constant (rather than a literal, or a shape check) is what makes
    /// that impossible to fake by editing this file alone.
    #[test]
    fn census_reports_the_linked_engine() {
        let c = census_json();
        assert_eq!(
            c["engine"].as_str(),
            Some(laterite_ags4_validator::ENGINE_FINGERPRINT),
            "the authority must report the engine it is compiled against"
        );
    }

    /// The schema version has to move when `engine` is added, even though `engine`
    /// is not a table. A launcher built before it answers with the field MISSING,
    /// and a missing engine is indistinguishable from one that simply has nothing
    /// to report — so without the bump a stale launcher opts itself out of the
    /// identity check in silence, which is the failure mode the whole census
    /// version exists to prevent.
    #[test]
    fn engine_arrived_with_a_schema_bump() {
        let c = census_json();
        let declared = c["census_version"]
            .as_u64()
            .expect("the dump declares a numeric schema version");
        assert!(
            declared >= 6,
            "census schema {declared} predates the `engine` field"
        );
        assert!(
            c["engine"].as_str().is_some_and(|s| !s.is_empty()),
            "a schema >= 6 dump that carries no engine is the exact shape a stale \
             launcher produces, and it must not come from a current build"
        );
    }

    /// The census must see every verb the tool actually dispatches. This is the
    /// assertion that makes the census an AUTHORITY rather than a third hand-list:
    /// it is derived from clap, and clap is what parses the real command line.
    #[test]
    fn census_reflects_every_clap_subcommand() {
        let c = census_json();
        let verbs: Vec<&str> = c["verbs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["verb"].as_str().unwrap())
            .collect();
        for expected in [
            "validate", "read", "fix", "diff", "merge", "certify", "rules",
        ] {
            assert!(
                verbs.contains(&expected),
                "census lost {expected}: {verbs:?}"
            );
        }
        assert!(
            !verbs.contains(&"help"),
            "clap's own `help` is not our door"
        );
    }

    /// The user-facing `SUBCOMMANDS` const (what the README documents, and what
    /// `test_wiki_cli_verbs` gates the guide against) must be exactly clap's
    /// VISIBLE verbs — no more, no less.
    ///
    /// This closes the THIRD hand-list. `SUBCOMMANDS` used to drive the
    /// default-subcommand pre-scan as well, so adding a hidden verb made
    /// `lat census` parse as `lat validate census`. The pre-scan now asks clap
    /// directly (`main.rs::with_default_subcommand`); this const answers the
    /// separate "what do we document" question and is pinned here.
    #[test]
    fn subcommands_const_is_faithful() {
        let visible: Vec<String> = Cli::command()
            .get_subcommands()
            .filter(|s| !s.is_hide_set() && s.get_name() != "help")
            .map(|s| s.get_name().to_string())
            .collect();
        let declared: Vec<String> = crate::cli::SUBCOMMANDS
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        assert_eq!(
            declared, visible,
            "cli::SUBCOMMANDS has drifted from clap's visible verbs — a verb added to \
             the Commands enum never reached the const (or vice versa)"
        );
        assert!(
            !declared.contains(&"census".to_string()),
            "census is a hidden machine door; it must not enter the user-facing list"
        );
    }

    /// `takes_value` must say which flags eat the next token — it is the column the
    /// other two launchers' parsers are diffed against, and a launcher that gets it
    /// wrong mis-parses the command line rather than merely mis-reporting it.
    ///
    /// Pinned because the first implementation asked `get_num_args()`, which clap
    /// leaves `None` unless someone set an explicit arity: every valued flag in the
    /// tool reported `takes_value: false`.
    #[test]
    fn census_knows_which_flags_take_a_value() {
        let c = census_json();
        let validate = c["verbs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["verb"] == "validate")
            .expect("validate is a verb");
        let arg = |n: &str| -> bool {
            validate["args"]
                .as_array()
                .unwrap()
                .iter()
                .find(|a| a["name"] == n)
                .unwrap_or_else(|| panic!("validate has {n}"))["takes_value"]
                .as_bool()
                .unwrap()
        };
        for valued in ["--dict-version", "--dict", "--encoding", "--index", "--out"] {
            assert!(arg(valued), "{valued} takes a value");
        }
        for boolean in [
            "--no-warnings",
            "--warnings-as-errors",
            "--show-fyi",
            "--check-files",
        ] {
            assert!(!arg(boolean), "{boolean} is a bare switch");
        }
    }

    /// A closed value-set must survive the reflection — this is how the census
    /// notices that one launcher still offers a retired mode (or lacks a new one).
    #[test]
    fn census_carries_closed_value_sets() {
        let c = census_json();
        let merge = c["verbs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["verb"] == "merge")
            .expect("merge is a verb");
        let clash = merge["args"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["name"] == "--on-type-clash")
            .expect("merge has --on-type-clash");
        let values: Vec<&str> = clash["values"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(values, ["error", "promote", "coerce", "widen", "round"]);
    }

    /// The `encodings` table and the positional args must survive reflection.
    ///
    /// `encodings` is a load-bearing census output: the `cp1252x` policy pin (an
    /// unknown label must resolve to `null`, never a silent UTF-8 fallback) and the
    /// `latin9` alias that only the binary once accepted. Positional arguments (a
    /// verb's `<file>`) are reflected as `<NAME>` so a launcher that drops one is
    /// still visible to the diff. Neither had an assertion — a blanked `encodings`
    /// table or a dropped-positionals arm went uncaught.
    #[test]
    fn census_carries_the_encodings_table_and_positional_args() {
        let c = census_json();

        // the encodings table: a known label resolves, an alias only the binary
        // once knew resolves, and the cp1252x typo is refused (the policy pin).
        let enc = &c["encodings"];
        assert_eq!(enc["utf-8"], "UTF-8");
        assert_eq!(enc["latin9"], "ISO-8859-15");
        assert_eq!(
            enc["cp1252x"],
            Value::Null,
            "an unknown label must resolve to null, not a silent fallback"
        );

        // positionals are reflected as <NAME> — validate's is present, not dropped.
        let validate = c["verbs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["verb"] == "validate")
            .expect("validate is a verb");
        let names: Vec<&str> = validate["args"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["name"].as_str().unwrap())
            .collect();
        assert!(
            names.iter().any(|n| n.starts_with('<') && n.ends_with('>')),
            "validate's positional argument is missing from the census: {names:?}"
        );
    }

    /// Each flag that takes a value reports the name clap shows it with, and
    /// that name is `hostopts`' (#1442); a switch and a positional report none.
    #[test]
    fn census_reports_each_value_flags_name_from_the_shared_table() {
        let c = census_json();
        let mut seen = 0;
        for verb in c["verbs"].as_array().unwrap() {
            for a in verb["args"].as_array().unwrap() {
                let name = a["name"].as_str().unwrap();
                if a["takes_value"] == true && name.starts_with("--") {
                    assert_eq!(
                        a["value_name"].as_str(),
                        laterite_ags4_hostopts::value_name(name),
                        "{name}"
                    );
                    seen += 1;
                } else {
                    assert_eq!(a["value_name"], Value::Null, "{name}");
                }
            }
        }
        assert!(seen > 0);
    }

    /// Each kind listed is one the parser raises, on the command line beside it.
    #[test]
    fn each_listed_clap_kind_is_raised_by_its_witness() {
        for (kind, argv) in CLAP_REFUSALS {
            let err = <Cli as clap::Parser>::try_parse_from(*argv)
                .err()
                .unwrap_or_else(|| panic!("{argv:?} parses"));
            assert_eq!(format!("{:?}", err.kind()), *kind, "{argv:?}");
            assert!(err.use_stderr(), "{kind} is a refusal, not help");
        }
    }

    /// The kinds a declaration in the parser can raise are on the list. Clap
    /// cannot be asked which kinds a parser raises, so each declaration that
    /// raises one is looked for in the parser itself: a parser that gains one
    /// the list does not name fails here, before the content gate is blind to
    /// it.
    #[test]
    fn every_kind_the_parser_can_raise_is_listed() {
        let listed: Vec<&str> = CLAP_REFUSALS.iter().map(|(k, _)| *k).collect();
        let cmd = Cli::command();
        let mut args: Vec<clap::Arg> = cmd.get_arguments().cloned().collect();
        let mut conflicts = false;
        for sub in cmd.get_subcommands() {
            args.extend(sub.get_arguments().cloned());
            conflicts |= sub.get_groups().next().is_some()
                || sub
                    .get_arguments()
                    .any(|a| !sub.get_arg_conflicts_with(a).is_empty());
        }
        let valued = |a: &clap::Arg| {
            matches!(
                a.get_action(),
                clap::ArgAction::Set | clap::ArgAction::Append
            )
        };
        // Always: an unknown flag, a subcommand left out, a bare `lat`.
        let mut needed = vec![
            "UnknownArgument",
            "MissingSubcommand",
            "DisplayHelpOnMissingArgumentOrSubcommand",
        ];
        if conflicts || args.iter().any(|a| a.get_long().is_some() && valued(a)) {
            // A pair refused together, and any single-use flag given twice.
            needed.push("ArgumentConflict");
        }
        if args
            .iter()
            .any(|a| !a.get_possible_values().is_empty() && valued(a))
            || args.iter().any(|a| a.get_long().is_some() && valued(a))
        {
            // A value outside a closed set, and an empty or missing one.
            needed.push("InvalidValue");
        }
        if args.iter().any(clap::Arg::is_required_set) {
            needed.push("MissingRequiredArgument");
        }
        if args
            .iter()
            .any(|a| a.get_num_args().is_some_and(|n| n.min_values() > 1))
        {
            needed.push("TooFewValues");
        }
        if args.iter().any(|a| a.get_long().is_some() && !valued(a)) {
            // `--json=1`: a value for a flag that takes none.
            needed.push("TooManyValues");
        }
        if args.iter().any(|a| {
            a.get_value_parser().type_id() != clap::builder::ValueParser::string().type_id()
                && a.get_value_parser().type_id()
                    != clap::builder::ValueParser::path_buf().type_id()
                && a.get_possible_values().is_empty()
                && valued(a)
        }) {
            // A number, or a number outside its range.
            needed.push("ValueValidation");
        }
        for kind in needed {
            assert!(listed.contains(&kind), "the parser can raise {kind}");
        }
    }

    /// Each verb the census says reads stdin is a verb clap dispatches: a name
    /// in `STDIN_VERBS` that is no verb would refuse `-` nowhere it meant to.
    #[test]
    fn census_stdin_verbs_are_real_verbs() {
        let c = census_json();
        let verbs: Vec<&str> = c["verbs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["verb"].as_str().unwrap())
            .collect();
        let stdin: Vec<&str> = c["stdin_verbs"]
            .as_array()
            .expect("the census carries stdin_verbs")
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(stdin, ["validate", "read", "fix", "certify"]);
        for verb in stdin {
            assert!(verbs.contains(&verb), "{verb} is not a verb");
        }
    }

    /// clap writes an argument group into a usage line as `<A|B|--c <C>>` once
    /// a member of it was read, and the two launchers cannot know a group
    /// clap's derive made up from a struct. So the parser declares none: a
    /// pair of flags refused together is a `conflicts_with` (#1442).
    #[test]
    fn no_verb_declares_an_argument_group() {
        for sub in Cli::command().get_subcommands() {
            let groups: Vec<String> = sub.get_groups().map(|g| g.get_id().to_string()).collect();
            assert!(groups.is_empty(), "{}: {groups:?}", sub.get_name());
        }
    }

    /// The usage line under a value given to a switch lists the flags read,
    /// as the launchers write it, and no group.
    #[test]
    fn a_usage_line_lists_the_flags_read_and_no_group() {
        for (argv, usage) in [
            (
                &["lat", "read", "--csv", "f.ags", "--json=1"][..],
                "Usage: lat read --csv --json <FILE> [GROUP]",
            ),
            (
                &["lat", "fix", "f.ags", "--in-place", "--risky=1"][..],
                "Usage: lat fix --in-place --risky <FILE>",
            ),
            (
                &["lat", "pack", "f", "o", "--level", "3", "--quiet=1"][..],
                "Usage: lat pack --quiet <INPUT> <OUTPUT>",
            ),
        ] {
            let err = <Cli as clap::Parser>::try_parse_from(argv)
                .err()
                .unwrap_or_else(|| panic!("{argv:?} parses"));
            let text = err.to_string();
            assert!(text.lines().any(|l| l == usage), "{argv:?}:\n{text}");
        }
    }
}
