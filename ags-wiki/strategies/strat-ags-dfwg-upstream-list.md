---
type: strategy
title: "AGS 4.2 improvement / AGS-DFWG upstream proposal list"
status: confirmed
tags: [strategy, register]
targets: [rule-19-group-name-format, rule-06-comma-no-embedded-crlf, rule-07-heading-order, rule-01-ascii, rule-08-typed-values]
divergence_hypothesis: "n/a — consolidated upstream register"
probe_files: []
expected_rust: ""
expected_python: ""
evidence: "synthesis of the upstream-reportable O-Ns + the probe-confirmed Rule 19 finding"
related: [observations-coverage-map, rule19-spec-allows-numbers-validator-may-not, upstream-reporting]
sources: []
---
# AGS 4.2 improvement / AGS-DFWG upstream proposal list

> [!note] The actionable output of the campaign for the *spec*: what
> to propose to the AGS Data Format Working Group. Drawn from the
> upstream-reportable O-Ns ([[observations-coverage-map]], whose set is
> generated from `observations.json`) plus the probe-confirmed Rule 19
> finding. The tiering and the wording of each proposal are ours; the
> membership is the catalogue's `upstream` flag.

## Tier 1 — concrete rule defects / mis-specifications
1. **Rule 19 prose vs reality** ([[O-06]], [[rule19-spec-allows-numbers-validator-may-not]] — *probe-confirmed*): 4.2 says "≤4, uppercase letters **and numbers**"; every standard group (0/319) and both validators enforce "exactly 4 uppercase letters". A spec-legal user-defined `AB12` is validator-rejected. **Propose: state "exactly 4 uppercase letters".**
2. **Rule 19b field-length** ([[O-07]]): the ≤4-char field-part limit is enforced by all but stated nowhere. **Propose: state it.**
3. **Rule 6 under-spec / python no-op** ([[O-02]]): a bare embedded CR in a quoted field violates Rule 6 but python's `rule_6` is a literal no-op. **Propose: Rule 6 must independently scan embedded CR/LF.**
4. **rule_7_2 crash** ([[O-08]]): duplicate HEADING can `IndexError` the whole python run. **Propose (python-ags4): bound-check.**
5. **Uncapped numeric-TYPE count → OOM** ([[O-49]]): the *n* in `nDP`/`nSF`/`nSCI` is read from the file and fed straight into a format width, so a crafted `9999999999SF` makes python-ags4 build a ~10 GB string. Any caller that renders a value to its expected form — Rule 8 fixes, XLSX export — is DoS-able by a malformed or hostile file. **Propose (python-ags4): clamp the count** (laterite clamps at 30). The strongest Tier 1 item: a defect, not an ambiguity.
6. **Rule 8 DT UNITs hard-coded to ISO8601** ([[O-38]]): python-ags4's `rule_8` DT branch passes `ISO8601` rather than translating the heading's declared UNIT pattern into a `format=` string, so spec-legal non-ISO date formats are flagged. **Propose (python-ags4): derive `format=` from the UNIT.** High priority — it fires on real European/US delivery files.
7. **A non-AGS4 file is reported as "missing mandatory groups"** ([[O-34]]): python-ags4 has no refuse path, so a tab-delimited Excel "save as text" export — or an empty file — is not rejected but *validated*, emitting Rules 13/14/15/17 as though the file were AGS4 with groups missing. Every such file has **zero** spec-valid quoted `"GROUP"` rows, so the honest verdict is "this is not AGS4 transfer format". The findings it does emit send the reader off to add a `PROJ` group to a spreadsheet. **Propose (python-ags4): detect non-CSV / empty input and refuse**, as it eventually does for AGS3. (laterite returns `NotAgs4`; the parity classifier holds this as a known divergence rather than an action.)

8. **Rule 10c merges the UNIT/TYPE pseudo-rows** ([[O-52]]): `rule_10c` left-merges the child table onto the parent including the HEADING/UNIT/TYPE rows, so an all-empty child key matches the parent's UNIT row and goes unreported — which is where python-ags4's permissive answer to [[O-39]] actually comes from. Legal input breaks the coincidence: give the parent's UNIT row a value under a KEY column and the child's own UNIT row is reported as an orphan; let a child's TYPE row type a KEY column differently from its parent's — the commoner shape, seen on a real delivery, and the departure [[O-59]] names — and the child's own TYPE row is, while the same tokens pass in a sibling whose parent happens to agree. **Propose (python-ags4): exclude the pseudo-rows from the merge**, then decide the empty-key case deliberately — either reading is defensible, inheriting one from a merge artifact is not.

9. **Rule 16a names a default concatenator that nobody applies** ([[O-54]] — *probe-confirmed on both engines*): 16a says the concatenation character *"shall be defined in TRAN_RCON"* with *"The default being \"+\""*. Neither laterite nor python-ags4 falls back to it — both split only when `TRAN_RCON` is populated — so a `PA` field of `"CP+RC"` in a file without that heading is reported as one undefined abbreviation rather than split into `CP` and `RC`, which are defined. Two independent implementations ignoring a stated default is better evidence the sentence is inert than either alone. **Propose: say the default applies when TRAN_RCON is absent, or drop it and let Rule 11b carry the requirement.**

10. **`DICT_PGRP` is required, permitted and unmentioned at once** ([[O-55]]): three clauses in the DICT group definition answer the same question three ways — the heading table's note makes it REQUIRED where `DICT_TYPE='GROUP'`, the Group Notes describe it as merely allowing the parent name to be included, and the Group Rules bullet that enumerates which headings shall carry data on a GROUP row omits it from both its lists. The HEADING side of the same group is consistent — every conditional-required there appears in both places — so this is an omission from one of two parallel lists. It decides whether a consumer may rely on a file-declared group's parent being present. **Propose: add `DICT_PGRP` to the GROUP bullet's shall-contain-data list.**

11. **A KEY heading owned outside the declared parent chain names a link nothing can check** ([[O-56]]): a GROUP carries one `DICT_PGRP` ([[O-55]]), and Rule 10c is written against it — so a KEY heading belonging to some other group is not in the tuple the rule looks up, and a reference through it can point at a row that does not exist on a file that validates clean. The dictionary ships the shape: `LBST` declares `LBSG` while keying on the whole `SAMP` tuple, and `PMTL` keyed on `PMTD_SEQ` while declaring `PMTG` until 4.1.1 dropped the heading. Both engines are silent, because both ask the same single-parent question. **Propose: declare the tighter parentage wherever the child's KEY tuple already contains the owner's whole tuple, and give the format a way to declare a second parent where it does not** — `LBST`'s SAMP link is as real as its LBSG one, and no edit to `DICT_PGRP` can express both.

12. **No rule says a TYPE cell may not be blank** ([[O-65]]): Rule 2b has the header rows fully define the data, Rule 8 has values follow the declared type and Rule 17 has every type used defined, yet none of them states that each heading carries a type. A blank TYPE cell therefore switches off every type-driven check on its column. python-ags4 reports it only because its Rule 17 reads the blank as a type code named `""`. **Propose: state under Rule 2b or Rule 17 that every heading has a non-blank TYPE.** (laterite reports it as an error related to Rule 2b.)

## Tier 2 — attribution / inference ambiguities
10. Missing HEADING filed under Rule 4 not 2b ([[O-04]]); ID-uniqueness folded into Rule 8 not 10a ([[O-11]]); non-standard GROUP-name not keyed off ([[O-17]]); no-duplicate-HEADING inferred ([[O-09]]); Rule 10c parentless hardcoded not data-driven ([[O-21]]).
10. **Rule 10c and empty KEY cells** ([[O-39]]): the spec never says whether an empty parent KEY *participates* in the link requirement. We read it as "no entry" rather than a missing link; the other reading is equally defensible, which is the problem. **Propose: say which.**

## Tier 3 — edition resolution (spec-silent, so both readings are legal)
11. **Bare `TRAN_AGS = "4.0"`** ([[O-30]], [[O-42]]): the spec doesn't say which 4.0 *patch* a bare `"4.0"` means. python-ags4 maps it statically to 4.0.3 — an alias never bumped when 4.0.4 shipped — which over-reports Rule 10c through the PMTL→PMTD hierarchy and mis-flags the eight 4.0.4-only headings as non-standard. laterite resolves to 4.0.4 (superset-safe) behind a content guard. **Propose: state that an unpatched edition means the newest patch** — and, to python-ags4, that the static alias is stale.

## Tier 4 — encoding, formats & ranges (our VARIANCEs worth raising)
12. Rule 1 "entirely ASCII" vs ubiquitous cp1252 ([[O-01]], [[O-32]]) — spec should mandate UTF-8 + a non-ASCII policy.
13. An empty UNIT on a `DT` heading ([[O-31]]) declares no format at all, so a value can't be checked against one. Flagging it is defensible, but python's `format ()` message text is opaque; the underlying condition is a producer-side data defect the spec could name.
14. **Dates outside pandas' `Timestamp` range are silently rejected** ([[O-33]]): python-ags4's Rule 8 runs `pd.to_datetime(..., errors='coerce')`, so any spec-valid date before 1677-09-21 or after 2262-04-11 becomes `NaT` and is reported as a type violation. That bound is an artifact of the implementation's date library, not an AGS requirement, and the spec sets no range at all. **Propose: state whether AGS4 bounds date values** — and, to python-ags4, that the current bound is accidental. (laterite matches the behaviour deliberately, because a year like `0018` in a 2025 survey *is* corrupt — but agreeing on the answer for the wrong reason is still worth raising.)
15. **An infinite value passes as a `U` number** ([[O-63]]): python-ags4's Rule 8 converts a `U` column with pandas and reports a cell that comes back missing. That rejects `nan` and a literal too large to represent, and accepts `inf` and `infinity`, which convert to an infinite number that is not missing. The data-type table describes `U` as a value of varying format and gives no grammar for a number. **Propose: state that a numeric type holds a finite number** — and, to python-ags4, test the `U` conversion for finiteness. (laterite rejects all three.)

## Related
[[observations-coverage-map]] · [[upstream-reporting]] · ags4-vs-ags5
