# lat

A clean-room Rust tool for the **AGS4** geotechnical transfer format. It can
validate, read, fix, diff and certify a file, and pack or lock it for transport,
with no Python at runtime. The `validate` capability is what `python-ags4`'s
`AGS4.check_file()` provides. A bare `lat <file.ags>` is shorthand for
`lat validate <file.ags>`.

## Usage

    lat <command> [options]
    lat <file.ags>            # shorthand for: lat validate <file.ags>
    lat <command> --help      # help for one command
    lat --readme              # this document

## Commands

    validate <file>   run the numbered AGS Format Rules and report (the default)
    read <file> [grp] dump a group's rows (table / --csv / --json), or list codes
    fix <file>        mechanically repair the file (safe fixes; --risky for more)
    diff <a> <b>      KEY-aware / type-aware revision delta between two files
    merge <files...>  reconcile 2+ deliveries of one project into one file (--out)
    certify <file>    mint the .ags.idx validity certificate for a clean file
    rules             print the AGS4 rule catalogue (no input file needed)
    pack <in> <out>   zstd-compress any file for transport (unpack reverses it)
    unpack <in> <out> restore a packed file
    lock <in> <out>   zstd + age passphrase-encrypt (unlock reverses it)
    unlock <in> <out> decrypt + decompress a locked file
    excel <in> <out>  convert AGS4 ↔ Excel (direction from the output extension)

## Global options

    --quiet           suppress the progress spinner

`--json` / `--ndjson` are per-verb, not global: a verb that renders a report
declares them, one that cannot never sees the flag. `validate` takes both;
`read` / `diff` / `merge` / `fix` / `rules` take `--json`. The verbs with no
report (certify / pack / unpack / lock / unlock / excel) reject them.

## Reading stdin

`-` as the file reads it from stdin on `validate`, `read`, `fix` and `certify`,
and a report names that input `<stdin>`. `--encoding` decodes stdin as it does a
file. Stdin has no folder and no name, so a verb that needs one is refused
(exit 5): `fix -` needs `--fix-out` and refuses `--in-place`, `certify -` needs
`--out`, and `validate -` refuses `--check-files`. The other verbs refuse `-`
(exit 5).

    lat validate - < delivery.ags
    curl -s https://example.com/delivery.ags | lat read - LOCA --csv

## validate <file>

    --dict-version <V>   bundled edition: auto (default — picked from the file's
                         TRAN_AGS) | 4.0.3 | 4.0.4 | 4.1 | 4.1.1 | 4.2.
                         With --dict, selects the overlay base.
    --dict <path>        custom dictionary (.ags or JSON) layered over a base
                         edition detected from the dictionary itself; overrides
                         of standard definitions are honoured with a warning.
                         A .ags one is read in --encoding; a byte that does not
                         decode is refused (exit 5), never replaced
    --dict-replace       (with --dict) treat it as a FULL REPLACEMENT — no base
                         edition contributes (cannot combine with --dict-version)
    --encoding <name>    source encoding: utf-8 (default) | cp1252 | latin1 |
                         iso-8859-1 | iso-8859-15 (latin1 ≈ Windows-1252)
    --no-warnings        errors only — suppress the WARNING tier (shown by default)
    --warnings-as-errors fail on warnings too (a compiler's -Werror). Warnings are
                         shown by default but do not decide the exit code; this
                         opts into that. Contradicts --no-warnings
    --show-fyi           include FYI-severity findings (e.g. Rule 1)
    --check-files        also run Rule 20's on-disk FILE/<fset>/<name> check
                         (refused when <file> is `-`, stdin)
    --json               machine-readable findings (pretty JSON)
    --ndjson             one flat JSON object per finding per line
    --out <path>         write the active format to <path> instead of stdout
    --json-out <path>    also tee the JSON report to <path>
    --index <path>       CONSUME an .ags.idx: a fresh (bytes unchanged), same-
                         engine, profile-covering cert lets the check SKIP the
                         rule engine; a stale / foreign cert is re-validated
    --max-findings-per-rule <N>
                         keep at most N findings per rule; past N a rule is only
                         counted. The exit code and every count still cover all
                         findings, and the report names each rule it cut
                         (`truncated` in --json, a closing record in --ndjson).
                         0 reports the counts alone
    --tui                interactive findings browser (needs the `tui` build feature)

## read <file> [group]

    Dump one group's rows as an aligned table (default), `--csv`, or `--json`;
    omit the group to list the file's group codes. <file> may be `-`, stdin. Raw file cells (faithful to the
    bytes); `--csv` / `--json` are byte-identical to the Python `lat read`.

    A group whose HEADING row names one heading twice (AGS4 Rule 7) cannot be
    a table. It is listed, and refused (exit 6) when it is the group asked for;
    the file's other groups read as usual.

    A file that is not AGS4 to read at all is refused (exit 4), as `validate`
    refuses it: one with no GROUP row (an empty file), one in AGS3's syntax,
    or bytes that are not UTF-8. `excel`, `fix`, `diff` and `merge` refuse
    each the same way, so no repaired or merged file carries a replaced byte.
    A byte the named `--encoding` does not decode is refused too, never
    replaced, so `--encoding utf-8` refuses what no flag refuses; cp1252 and
    latin1 decode every byte.

    --csv                CSV output (RFC-4180 quoting) instead of the table
    --out <path>         write to <path> instead of stdout
    --encoding <name>    source encoding: utf-8 (default) | cp1252 | latin1 |
                         iso-8859-1 | iso-8859-15 (latin1 ≈ Windows-1252)
    --recover-duplicate-headings
                         read a group that repeats a heading, each repeat
                         suffixed `__2`, `__3`, …. This recovers the data; it
                         does not repair the file (`lat fix --risky` does)
    --truncate-excess-fields
                         read a DATA row with more fields than its group has
                         headings, dropping the extra values. The row comes
                         back shortened: this salvages data, it does not
                         repair the file. Without it such a row is refused
                         (exit 6)

## fix <file>

    --risky              also apply the intent-guessing fixes (duplicate-heading
                         rename, date rewrites that need a guess, smart-
                         quote→ASCII). Default: the SAFE fixes only.
    --in-place           overwrite the source file in place
    --fix-out <path>     write the repaired file to <path>
                         (default: a sibling <file>.fixed.ags; required when
                         <file> is `-`, stdin)
                         (also honours --dict-version / --dict / --encoding)
    --json               machine-readable {file, dest, applied, residual} report
                         (the file is written either way; exit 0 clean / 1 residual),
                         plus "skipped" when a requested rewrite was left undone
    --on-code-case <MODE> ABBR codes under one heading that differ only by
                          letter case ("Undisturbed" / "UNDISTURBED"):
                          keep      leave every spelling as written (default)
                          standard  rewrite a set to the edition's standard
                                    code when exactly one matches it ignoring
                                    case, in ABBR and every PA cell under that
                                    heading; none or several leaves it as
                                    written. Applies without --risky
    --recode <PATH>       a JSON file of rewrites you name,
                          {"HEADING": {"FROM": "TO"}}; applied like
                          --on-code-case standard and before it. A heading the
                          file does not type PA, or a code it does not use, is
                          refused (exit 5). A rewrite giving two rows one KEY is
                          not made: that set is left as written and named in a
                          "left ... as written" line, not counted as residual
    --on-date-mismatch <SIDE> a DT column whose values do not follow the UNIT
                          it declares, judged as a whole column:
                          values    rewrite the values into the declared format
                                    (default). Every value in one other form:
                                    one fix for the column, safe when each
                                    reads one way only, --risky when day and
                                    month cannot be told apart. Only some
                                    values off: --risky converts each readable
                                    one on its own
                          unit      rewrite the UNIT to declare the values as
                                    they stand, and list the new unit in the
                                    UNIT group when it is missing. Needs
                                    --risky (exit 5 without it) and a column
                                    whose every value shares one form
                          A value that is no real date is never changed
    --only <RULES>        apply only the fixes for these rules, a comma-separated
                          list of the rule labels `lat rules` marks fixable
                          (e.g. --only 8,4). --risky still decides whether a
                          risky fix among them is applied
    --exclude <RULES>     apply every fix but those for these rules, as for
                          --only. --recode, --on-code-case standard and
                          --on-date-mismatch unit are refused (exit 5) when
                          --only / --exclude leave their rule (16, 8) out

## diff <a> <b>

    Compares <a> (baseline) against <b> (revision): a per-group
    +added -removed ~changed summary, or the full RevisionDelta with --json.
    (also honours --dict-version / --dict / --encoding — a --dict dictionary
    supplies the KEY headings rows are matched on)

    --max-rows-per-group <N>
                         list at most N added, removed or changed rows per group
                         in --json; the counts still cover every row. 0 lists
                         none
    --truncate-excess-fields
                         compare a DATA row with more fields than its group
                         has headings without the extra values, as `read`
                         does with the flag. Without it such a row is refused
                         (exit 6), as `read` refuses it

## merge <files...>

    Reconcile two or more deliveries of one project into a single file. Files
    merge in argument order — a LATER file wins a KEY conflict — and rows are
    matched by their dictionary KEY headings, so a re-sorted borehole list still
    merges onto its prior self. The merge is a union: a row present in only one
    file is kept (silence is not deletion). A column two files typed differently
    ERRORS by default; --on-type-clash chooses how to settle it. A conflicting
    UNIT is fatal in EVERY mode (TYPE has an absorber, X; UNIT has none).
    Every value is written as its file had it: one that does not fit its
    column's TYPE is not repaired, `lat validate` reports it on the merged file
    as it does on the input, and `lat fix` on the merged file repairs it. merge
    changes a value only where a flag asks (--on-type-clash promote / coerce /
    round, --on-code-case, --recode) and says so in a warning.
    A UNIT or TYPE every file left blank is written blank, not filled
    from the dictionary.
    --json emits the {warnings, revisions} audit.
    (also honours --dict-version / --dict / --encoding — a --dict dictionary is
    the dictionary for the whole merge: KEY headings, column order, the
    UNIT/TYPE of a stamped TRAN)

    --out <path>          write the merged file here (REQUIRED — never a default
                          over an input)
    --on-type-clash <MODE>  how to settle a heading the files typed differently:
                          error   refuse (default)
                          promote keep the greatest precision when every code is
                                  nDP (2DP + 5DP -> 5DP), zero-padding the coarser
                                  values (10.00 -> 10.00000). Never rounds, never
                                  demotes
                          coerce  promote, and a column one file declared X joins
                                  the typed column (2DP + X -> 2DP). Values are
                                  zero-padded; one that is not a number is kept
                                  as written and warned
                          widen   always finishes: U (any number) when every
                                  code is a number type, X (text) otherwise. No
                                  value is rewritten
                          round   take the coarsest precision when every code is
                                  nDP (2DP + 1DP -> 1DP) and round half away
                                  from zero (12.55 -> 12.6). Refuses a KEY
                                  heading
                          promote, coerce and round stop (exit 6), naming every
                          column they could not settle, rather than turn a
                          column to text
    --on-missing-tran <MODE>  what to do when no --tran-* stamp is given and the
                          deliveries carry TRAN rows of their own:
                          reconcile  merge TRAN like any other group and warn
                                     (default). Every delivery's TRAN row survives
                                     — TRAN_ISNO is a KEY heading and issue numbers
                                     differ — and Rule 14 allows exactly one
                          error      refuse, before anything is written to --out
    --dict-rows <MODE>    what to do with the deliveries' unioned DICT rows:
                          keep   write them as reconciled (default)
                          prune  drop rows restating a standard group or
                                 heading, or defining one the merged file
                                 lacks; DICT moves after the other groups and
                                 is left out if no row remains. Never adds a
                                 finding
    --row-order <ORDER>   the order the merged rows are written in:
                          input  first-seen order across the deliveries
                                 (default)
                          key    each group sorted by its KEY headings:
                                 numeric TYPEs by value, others in natural
                                 order (BH2 before BH10), blanks last.
                                 TRAN/TYPE/UNIT/ABBR/DICT stay as given.
                                 Applied after reconciliation, so it never
                                 changes which row wins
    --on-code-case <MODE> ABBR codes under one heading that differ only by
                          letter case ("Undisturbed" / "UNDISTURBED") are
                          always warned (abbr_code_case); this decides
                          whether they are rewritten:
                          keep      leave every spelling as written (default)
                          standard  rewrite a set to the edition's standard
                                    code when exactly one matches it ignoring
                                    case, in ABBR and every PA cell under that
                                    heading; none or several leaves it as
                                    written. Runs before reconciliation, so a
                                    settled case difference is not a revision
    --recode <PATH>       a JSON file of rewrites you name,
                          {"HEADING": {"FROM": "TO"}}; applied like
                          --on-code-case standard and before it. A heading no
                          delivery types PA, or a code none uses, is refused.
                          A rewrite giving two rows one KEY is refused (exit 6)
    --tran-issue <ISNO>   stamp a synthesised merge-TRAN (needs all five --tran-*
                          below; records the inputs' ISNOs/dates in TRAN_REM for
                          provenance)
    --tran-date <DATE>    the merge-TRAN production date (yyyy-mm-dd)
    --tran-producer <NAME>    TRAN_PROD for the merge-TRAN
    --tran-recipient <NAME>   TRAN_RECV for the merge-TRAN
    --tran-status <STATUS>    TRAN_STAT for the merge-TRAN
    --tran-description <TEXT> TRAN_DESC — what was transferred (optional)
    --tran-remarks <TEXT>     TRAN_REM — appended to the provenance note, not
                              substituted for it (optional)
    --truncate-excess-fields  merge a DATA row with more fields than its group
                              has headings without the extra values, as `read`
                              does with the flag. Without it such a row is
                              refused (exit 6), as `read` refuses it
    --mode <MODE>         what the write that ends the merge does about
                          findings on the merged file, as the libraries'
                          merge(mode=):
                          report   write every value as merge left it
                                   (default)
                          autofix  also apply the validator's safe repairs;
                                   the merge report does not list them (`lat
                                   fix` on the merged file does)
                          strict   refuse a merged file with an
                                   error-severity finding (exit 6), writing
                                   nothing

## certify <file>

    --out <path>         write the certificate to <path> (default <file>.ags.idx;
                         required when <file> is `-`, stdin)
                         (also honours --dict-version / --dict / --encoding)

## rules

    --json               emit the raw machine-readable rules_meta.json

## transport: pack / unpack / lock / unlock

    Package any file (`.ags`, anything) for storage or transfer.
    `pack` / `unpack` are zstd; `lock` / `unlock` add an age passphrase envelope
    (zstd inside a standard age file — recoverable with stock `age` + `zstd`). The
    passphrase is NEVER a flag (argv leaks into `ps` + shell history): the
    precedence is `--password-file` → `$LAT_TRANSPORT_PASSWORD` → an interactive
    prompt. On by default; a `--no-default-features` build drops age/zstd entirely.

    pack <in> <out> [--level N]           zstd level 1–22 (default 9); 0 is zstd's
                                          own default, a negative level is faster
                                          and compresses less
    unpack <in> <out>
    lock <in> <out> [--level N] [--log-n N] [--password-file <path>]
                     scrypt work factor log2(N), 1–20, default 18 (the
                     interop tier)
    unlock <in> <out> [--password-file <path>]

## excel <in> <out>

    Convert between AGS4 and Excel. The direction is inferred from the OUTPUT
    extension: `.xlsx` ⇒ export (AGS4 → Excel, one sheet per group), `.ags` ⇒
    import (Excel → AGS4). On by default; `--no-default-features` drops it.

    --export             force AGS4 → Excel (else inferred from the output)
    --import             force Excel → AGS4
    --no-format-numeric  (import) leave numeric-looking columns as text
    --recover-duplicate-headings
                         (export) write a file holding a group that repeats a
                         heading (AGS4 Rule 7), each repeat suffixed `__2`,
                         `__3`, …, as `lat read` reads it. Without it such a
                         file is refused (exit 6). This recovers the data; it
                         does not repair the file (`lat fix --risky` does)
    --truncate-excess-fields
                         (export) write a DATA row with more fields than its
                         group has headings, dropping the extra values, as
                         `lat read` reads it. Without it such a row is refused
                         (exit 6). The row is written shortened: this salvages
                         data, it does not repair the file
    --groups <CODES>     (export) write only these groups, one sheet each, in
                         this order: a comma-separated list (e.g. LOCA,SAMP). A
                         group the file lacks is skipped with a warning; a group
                         that repeats a heading is refused only when named here
    --encoding <name>    (export) source encoding, as for validate
                         each (export) flag is refused (exit 5) on an import

## Dictionary auto-selection

By default the edition is chosen **per file from its `TRAN_AGS`**: an exact
bundled match wins (`4.0.3/4.0.4/4.1/4.1.1/4.2`), else the newest bundled patch
of that `major.minor` (`4.0`→4.0.4, `4.1.5`→4.1.1), else a fallback to 4.1.1
(matching python-ags4's `LATEST_DICT_VERSION`). AGS 3.x is refused (exit 4)
rather than silently validated against an AGS4 schema. `--dict-version` forces
one edition regardless.

## Output

Human table on a TTY (coloured unless `NO_COLOR`); `--json` for a nested
`{file, findings:{rule:[{line,group,desc}]}}` document; `--ndjson` for a stream.
Progress is on stderr; the report on stdout.

## Exit codes

Errors decide the verdict. A warning is REPORTED, not fatal. The exit code and
the findings table answer different questions, and `--warnings-as-errors` is what
joins them.

    0  the file passed
    1  the file failed
    3  file not found / unreadable
    4  not UTF-8 / not an AGS4 file / unsupported AGS edition (3.x) / bad input
    5  bad arguments
    6  schema violation

## Examples

    lat delivery.ags                        # human table (= lat validate)
    lat validate delivery.ags --json | jq . # machine-readable
    lat validate delivery.ags --dict-version 4.2
    lat validate - < delivery.ags           # the file on stdin
    lat fix delivery.ags                    # → delivery.fixed.ags
    lat fix delivery.ags --in-place         # repair in place
    lat fix delivery.ags --risky --fix-out clean.ags
    lat read delivery.ags                   # list the group codes
    lat read delivery.ags LOCA --csv        # dump one group as CSV
    lat diff old.ags new.ags                # revision delta
    lat merge phase1.ags phase2.ags --out all.ags        # reconcile deliveries
    lat merge a.ags b.ags --out m.ags --on-type-clash promote  # keep max nDP
    lat certify delivery.ags                # → delivery.ags.idx (if clean)
    lat validate delivery.ags --index delivery.ags.idx  # skip the engine if fresh
    lat rules                               # the rule catalogue
    lat pack delivery.ags delivery.ags.zst  # zstd-compress for transport
    lat lock delivery.ags delivery.ags.age  # + age passphrase (prompts)
    lat unlock delivery.ags.age out.ags --password-file pw.txt
    lat excel delivery.ags delivery.xlsx    # AGS4 → Excel (one sheet per group)
    lat excel delivery.xlsx out.ags         # Excel → AGS4

> The clean-room boundary, licence, and bundled-dictionary provenance are
> documented in the crate's `README.md` and `data/PROVENANCE.md`.
