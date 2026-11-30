"""`laterite.merge` — reconcile N AGS4 deliveries of one project into one file
(the Python face of the shared `laterite-ags4-merge` leaf). These assert the
real merged bytes + the warnings/revisions audit, not just "it runs"."""

import builtins

import laterite
import pytest

# Two deliveries of one project. LOCA is keyed on LOCA_ID.
#   file A: BH1 (NATE 100.00, GL 10.00), BH2 (NATE 200.00, GL 20.00)
#   file B: BH1 (NATE 100.00, GL 11.50 — a real GL revision, identical NATE),
#           BH3 (NATE 300.00, GL 30.00 — a new row)
# B also RE-TYPES LOCA_NATE 2DP -> X: the TYPE conflict strict mode rejects.
_A = "\r\n".join(
    [
        '"GROUP","PROJ"',
        '"HEADING","PROJ_ID","PROJ_NAME"',
        '"UNIT","",""',
        '"TYPE","ID","X"',
        '"DATA","P1","Demo"',
        '"GROUP","LOCA"',
        '"HEADING","LOCA_ID","LOCA_NATE","LOCA_GL"',
        '"UNIT","","m","m"',
        '"TYPE","ID","2DP","2DP"',
        '"DATA","BH1","100.00","10.00"',
        '"DATA","BH2","200.00","20.00"',
        "",
    ]
)
_B = "\r\n".join(
    [
        '"GROUP","PROJ"',
        '"HEADING","PROJ_ID","PROJ_NAME"',
        '"UNIT","",""',
        '"TYPE","ID","X"',
        '"DATA","P1","Demo"',
        '"GROUP","LOCA"',
        '"HEADING","LOCA_ID","LOCA_NATE","LOCA_GL"',
        '"UNIT","","m","m"',
        '"TYPE","ID","X","2DP"',
        '"DATA","BH1","100.00","11.50"',
        '"DATA","BH3","300.00","30.00"',
        "",
    ]
)


def test_merge_result_shape_and_bytes_reparse():
    """A widened merge returns a real MergeResult whose bytes re-parse as AGS4."""
    res = laterite.merge(_A, _B, on_type_clash="widen")
    assert isinstance(res, laterite.MergeResult)
    assert isinstance(res.bytes, builtins.bytes)
    assert res.bytes.startswith(b'"GROUP"')
    assert isinstance(res.warnings, list)
    assert isinstance(res.revisions, list)
    # The merged bytes are valid AGS4 (emit re-validates), so read() accepts them.
    doc = laterite.read(res.bytes)
    assert doc is not None
    assert res.text == res.bytes.decode("utf-8")


def test_merge_union_keeps_every_borehole():
    """Union, not intersection: BH2 (A-only) and BH3 (B-only) both survive."""
    text = laterite.merge(_A, _B, on_type_clash="widen").text
    for bh in ("BH1", "BH2", "BH3"):
        assert f'"{bh}"' in text, f"{bh} dropped from the union: {text!r}"


def test_merge_recency_last_argument_wins():
    """A later file wins a KEY conflict — BH1's GL becomes B's 11.50, not A's 10.00."""
    loca = _loca_rows(laterite.merge(_A, _B, on_type_clash="widen").text)
    bh1 = next(r for r in loca if r[0] == "BH1")
    assert bh1[2] == "11.50"


def test_merge_reports_the_real_revision_only():
    """revisions names BH1's GL change; the type-widened but unchanged NATE is NOT
    a revision (identical raw value across a 2DP->X widen)."""
    res = laterite.merge(_A, _B, on_type_clash="widen")
    revs = [r for r in res.revisions if r["group"] == "LOCA"]
    assert len(revs) == 1
    r = revs[0]
    assert r["key"] == ["BH1"]
    assert r["changed"] == ["LOCA_GL"]
    assert "LOCA_NATE" not in r["changed"]
    assert r["winner_file"] == 1  # the later argument


def test_merge_strict_type_conflict_raises():
    """Strict (default): LOCA_NATE typed 2DP vs X is an unreconcilable conflict."""
    with pytest.raises(laterite.MergeConflictError) as ei:
        laterite.merge(_A, _B)
    assert ei.value.exit_code == 6
    assert "LOCA_NATE" in str(ei.value)


def test_merge_synthesises_a_merge_tran(tmp_path):
    """A complete tran stamps a synthesised merge-TRAN; save() writes bytes."""
    res = laterite.merge(
        _A,
        _B,
        on_type_clash="widen",
        tran=laterite.TranStamp(
            issue="9",
            date="2024-05-01",
            producer="Merger",
            recipient="Client",
            status="Merged",
        ),
    )
    assert '"GROUP","TRAN"' in res.text
    assert '"9"' in res.text
    out = res.save(tmp_path / "merged.ags")
    assert out.read_bytes() == res.bytes


def test_merge_needs_two_sources():
    with pytest.raises(ValueError, match="at least two"):
        laterite.merge(_A)


def _loca_rows(text: str) -> list[list[str]]:
    """The LOCA DATA rows of a merged AGS4 document as unquoted field lists."""
    rows, in_loca = [], False
    for line in text.splitlines():
        fields = [f.strip('"') for f in line.split(",")]
        if fields[0] == "GROUP":
            in_loca = len(fields) > 1 and fields[1] == "LOCA"
        elif in_loca and fields[0] == "DATA":
            rows.append(fields[1:])
    return rows


# --- UNIT reconciliation (laterite-dev#501) -------------------------------------------
# TYPE has a universal absorber (`X`); UNIT has none. So a unit clash is fatal in
# EVERY mode — the one place merge is deliberately less forgiving than it is about
# types. Before this, merge took the first non-empty UNIT, discarded the other,
# raised NO warning, and produced a file in which `10500.00` mm was labelled as
# metres — and since both values are valid `2DP` numbers, nothing downstream could
# ever catch it.

_UNIT_M = "\r\n".join(
    [
        '"GROUP","PROJ"',
        '"HEADING","PROJ_ID"',
        '"UNIT",""',
        '"TYPE","ID"',
        '"DATA","P1"',
        '"GROUP","LOCA"',
        '"HEADING","LOCA_ID","LOCA_GL"',
        '"UNIT","","m"',
        '"TYPE","ID","2DP"',
        '"DATA","BH01","10.00"',
        "",
    ]
)
_UNIT_MM = _UNIT_M.replace('"UNIT","","m"', '"UNIT","","mm"').replace(
    '"DATA","BH01","10.00"', '"DATA","BH02","10500.00"'
)


@pytest.mark.parametrize("mode", ["error", "promote", "coerce", "widen", "round"])
def test_conflicting_units_are_fatal_in_every_mode(mode):
    """The other modes settle a TYPE clash — but none may absorb a UNIT
    clash. There is no supertype of metres and millimetres, and picking one
    silently mislabels the other file's values."""
    with pytest.raises(laterite.MergeConflictError) as exc:
        laterite.merge(_UNIT_M, _UNIT_MM, on_type_clash=mode)
    assert exc.value.exit_code == 6
    msg = str(exc.value)
    assert "LOCA_GL" in msg, "the offending heading must be named"
    assert "m" in msg and "mm" in msg, "both declared units must be reported"
    assert "will not convert units" in msg
    # The hint must not send the caller in a circle: no mode can fix this.
    assert "--on-type-clash" not in msg.lower()


def test_a_blank_unit_is_not_a_conflict():
    """Guards the fix against over-erroring: blank means *unspecified*, not a
    competing claim. A sparse delivery routinely leaves UNIT empty, so treating
    blank-vs-`m` as a conflict would break ordinary merges."""
    blank = _UNIT_M.replace('"UNIT","","m"', '"UNIT","",""')
    other = _UNIT_M.replace('"DATA","BH01","10.00"', '"DATA","BH02","12.00"')
    merged = laterite.merge(blank, other)  # strict, and must NOT raise
    assert '"UNIT","","m"' in merged.text, "the declared unit must survive"


# --- the type-clash lattice (laterite-dev#500) ----------------------------------------
# `widen` is byte-faithful but throws the TYPE away, and `X` is the LEAST
# informative resolution available. `promote` keeps the column numeric when every
# clashing code is nDP: max precision, coarser values zero-padded. Rule 8 demands a
# value match its declared TYPE exactly, so promote is the one mode that rewrites a
# cell — and it may only ever ADD trailing zeros, never round.

#: Same borehole list, but LOCA_GL is typed 2DP in one delivery and 5DP in the other.
_DP2 = _UNIT_M  # BH01, LOCA_GL "10.00", TYPE 2DP, UNIT m
_DP5 = _UNIT_M.replace('"TYPE","ID","2DP"', '"TYPE","ID","5DP"').replace(
    '"DATA","BH01","10.00"', '"DATA","BH02","20.12345"'
)


def test_promote_keeps_the_greatest_precision_and_pads_the_coarser_values():
    res = laterite.merge(_DP2, _DP5, on_type_clash="promote")

    assert '"TYPE","ID","5DP"' in res.text, "the merged column keeps 5DP, not X"
    assert _loca_rows(res.text) == [
        ["BH01", "10.00000"],  # padded 2 -> 5 places; no digit changed
        ["BH02", "20.12345"],  # already 5DP; untouched
    ]

    warned = [w for w in res.warnings if w["kind"] == "type_promoted"]
    assert len(warned) == 1, f"promote must announce itself: {res.warnings}"
    assert warned[0]["heading"] == "LOCA_GL"
    assert "5DP" in warned[0]["message"]


def test_widen_between_number_types_stops_at_u_and_rewrites_nothing():
    """The contrast with promote: same inputs, `widen` gives up the precision but
    goes no further than `U` (#1276; it used to make this column `X`)."""
    res = laterite.merge(_DP2, _DP5, on_type_clash="widen")
    assert '"TYPE","ID","U"' in res.text
    assert _loca_rows(res.text) == [["BH01", "10.00"], ["BH02", "20.12345"]]
    assert [w["kind"] for w in res.warnings if w["kind"].startswith("type_")] == [
        "type_widened_to_u"
    ]


def test_error_is_the_default_and_names_both_escape_hatches():
    with pytest.raises(laterite.MergeConflictError) as exc:
        laterite.merge(_DP2, _DP5)  # no on_type_clash -> "error"
    msg = str(exc.value)
    assert "LOCA_GL" in msg
    assert "promote" in msg and "widen" in msg, f"offer BOTH ways out: {msg}"


def test_significant_figures_never_promote():
    """Zero-padding nDP is a formatting change; zero-padding nSF would assert
    measurement precision the instrument never resolved. So promote stops — it
    used to fall back to X, handing text to a caller who asked for numbers (#1276)."""
    sf3 = _UNIT_M.replace('"TYPE","ID","2DP"', '"TYPE","ID","3SF"')
    sf5 = _UNIT_M.replace('"TYPE","ID","2DP"', '"TYPE","ID","5SF"').replace(
        '"DATA","BH01","10.00"', '"DATA","BH02","20.123"'
    )
    with pytest.raises(laterite.MergeConflictError) as exc:
        laterite.merge(sf3, sf5, on_type_clash="promote")
    assert exc.value.exit_code == 6
    assert "on_type_clash=promote" in str(exc.value)
    assert "LOCA.LOCA_GL" in str(exc.value)


# --- the ladder (#1276) -------------------------------------------------------
# promote < coerce < widen each try harder to keep a number, and none falls back
# to another: promote, coerce and round stop, naming every column they could not
# settle, rather than turn a column to text.

#: The issue's own shape: one delivery types the depth 2DP, the other X.
_TYPED = _UNIT_M.replace("LOCA_GL", "LOCA_FDEP").replace("10.00", "12.50")
_AS_TEXT = _TYPED.replace('"TYPE","ID","2DP"', '"TYPE","ID","X"').replace(
    '"DATA","BH01","12.50"', '"DATA","BH02","8.5"\r\n"DATA","BH03","about 9"'
)


def test_promote_stops_naming_every_column_it_could_not_settle():
    two = _A.replace('"TYPE","ID","2DP","2DP"', '"TYPE","ID","3SF","X"')
    with pytest.raises(laterite.MergeConflictError) as exc:
        laterite.merge(_A, two, on_type_clash="promote")
    msg = str(exc.value)
    assert "could not settle 2 column(s)" in msg
    assert "LOCA.LOCA_NATE" in msg and "LOCA.LOCA_GL" in msg, msg
    assert "widen" in msg, f"names the mode that always finishes: {msg}"


def test_coerce_keeps_the_column_numeric_and_the_text_value_as_written(tmp_path):
    res = laterite.merge(_TYPED, _AS_TEXT, on_type_clash="coerce")

    assert '"TYPE","ID","2DP"' in res.text
    assert _loca_rows(res.text) == [
        ["BH01", "12.50"],
        ["BH02", "8.50"],  # padded, never rounded
        ["BH03", "about 9"],  # kept byte for byte
    ]
    kinds = [w["kind"] for w in res.warnings if w["heading"] == "LOCA_FDEP"]
    assert kinds == ["type_coerced", "coerce_value_kept_verbatim"], res.warnings
    assert res.warnings[-1]["message"].startswith("1 value(s) in LOCA.LOCA_FDEP")

    # Rule 8 reports the one value that is not a number, and nothing else does.
    found = laterite.validate(res.bytes).findings
    rule8 = found.filter(found["rule"] == "AGS Format Rule 8")
    assert rule8.height == 1, found
    assert "about 9" in rule8["desc"][0]

    # Read back it is a number column, with a null where the text was...
    merged = laterite.read(res.bytes)
    assert merged["LOCA"]["LOCA_FDEP"].to_list() == [12.5, 8.5, None]
    # ...and saving it again still writes what the producer wrote.
    assert b'"DATA","BH03","about 9"' in merged.save(tmp_path / "o.ags").read_bytes()


def _rule8(doc) -> list[str]:
    found = laterite.validate(doc).findings
    return found.filter(found["rule"] == "AGS Format Rule 8")["desc"].to_list()


def test_coerce_writes_a_number_it_cannot_pad_exactly_as_written():
    """A kept value used to be shortened by the write that followed the merge
    (`8.555` came out `8.55`), straight after the warning said it was kept (#1278)."""
    too_precise = _AS_TEXT.replace("about 9", "8.555")
    res = laterite.merge(_TYPED, too_precise, on_type_clash="coerce")

    assert _loca_rows(res.text) == [
        ["BH01", "12.50"],
        ["BH02", "8.50"],  # merge padded it, and it is still written padded
        ["BH03", "8.555"],  # merge kept it, and nothing after merge rounds it
    ]
    kept = [w for w in res.warnings if w["kind"] == "coerce_value_kept_verbatim"]
    assert len(kept) == 1, res.warnings
    assert kept[0]["message"].startswith("1 value(s) in LOCA.LOCA_FDEP")
    assert "emit step" not in kept[0]["message"]

    (reported,) = _rule8(res.bytes)
    assert "8.555" in reported


def test_promote_writes_a_number_it_cannot_pad_exactly_as_written():
    invalid_at_source = _DP2.replace('"BH01","10.00"', '"BH01","10.0000012"')
    res = laterite.merge(invalid_at_source, _DP5, on_type_clash="promote")

    assert '"TYPE","ID","5DP"' in res.text
    assert _loca_rows(res.text) == [["BH01", "10.0000012"], ["BH02", "20.12345"]]
    kept = [w for w in res.warnings if w["kind"] == "promote_value_kept_verbatim"]
    assert len(kept) == 1, res.warnings

    (reported,) = _rule8(res.bytes)
    assert "10.0000012" in reported


# --- every value is written as its input had it (#1302) -------------------------
# Until #1302 the write that ended a merge applied `fix`'s safe repairs, so a
# value that did not fit its column's TYPE came out changed with nothing in
# `warnings` or `revisions` to say so. #1278 above stopped that for the values
# a `*_value_kept_verbatim` warning counts; this is the rule for every value.

_DP1_A = _UNIT_M.replace('"TYPE","ID","2DP"', '"TYPE","ID","1DP"').replace(
    '"DATA","BH01","10.00"', '"DATA","BH01","8.555"\r\n"DATA","BH02","10.0"'
)
_DP1_B = _UNIT_M.replace('"TYPE","ID","2DP"', '"TYPE","ID","1DP"').replace(
    '"DATA","BH01","10.00"', '"DATA","BH03","12.55"\r\n"DATA","BH04","7.5"'
)


def test_merge_writes_a_value_that_does_not_fit_its_type_as_given():
    """The issue's table: two `1DP` files, merged plainly, no clash anywhere."""
    res = laterite.merge(_DP1_A, _DP1_B)

    assert _loca_rows(res.text) == [
        ["BH01", "8.555"],  # was 8.6
        ["BH02", "10.0"],
        ["BH03", "12.55"],  # was 12.6
        ["BH04", "7.5"],
    ]
    assert res.warnings == [] and res.revisions == []

    # Reported on the merged file exactly as on the inputs.
    assert _rule8(res.bytes) == _rule8(_DP1_A) + _rule8(_DP1_B)
    assert len(_rule8(res.bytes)) == 2

    # `fix` on the merged file is the repair, and it says what it did.
    fixed = laterite.fix(data=res.bytes)
    assert _loca_rows(fixed.text) == [
        ["BH01", "8.6"],
        ["BH02", "10.0"],
        ["BH03", "12.6"],
        ["BH04", "7.5"],
    ]
    assert [f["kind"] for f in fixed.applied] == ["reformat_numeric"] * 2


@pytest.mark.parametrize(
    "value",
    ["8.5", "8.555", "+1", ".5", "1e3", " 8.50 ", "n/a", "", "8.50"],
)
def test_merge_writes_each_spelling_of_a_value_as_given(value):
    """Too few decimals, too many, a number written another way, padding, text,
    an empty cell, and a valid value: none is merge's to rewrite."""
    a = _UNIT_M.replace('"BH01","10.00"', f'"BH01","{value}"')
    res = laterite.merge(a, _UNIT_M.replace("BH01", "BH02"))

    assert _loca_rows(res.text) == [["BH01", value], ["BH02", "10.00"]]
    assert _rule8(res.bytes) == _rule8(a)


def test_merge_writes_a_date_column_and_a_padded_code_as_given():
    """The two repairs that were not Rule 8's number reformat: a `DT` column
    whose every value is in another form than its UNIT declares, and a `PA`
    code with a space before it."""
    a = "\r\n".join(
        [
            '"GROUP","PROJ"',
            '"HEADING","PROJ_ID"',
            '"UNIT",""',
            '"TYPE","ID"',
            '"DATA","P1"',
            '"GROUP","ABBR"',
            '"HEADING","ABBR_HDNG","ABBR_CODE","ABBR_DESC"',
            '"UNIT","","",""',
            '"TYPE","X","X","X"',
            '"DATA","LOCA_TYPE","CP","Cable percussion"',
            '"GROUP","LOCA"',
            '"HEADING","LOCA_ID","LOCA_TYPE","LOCA_STAR"',
            '"UNIT","","","yyyy-mm-dd"',
            '"TYPE","ID","PA","DT"',
            '"DATA","BH01"," CP","18/08/2020"',
            "",
        ]
    )
    b = a.replace('"BH01"," CP","18/08/2020"', '"BH02","CP","25/12/2021"')
    res = laterite.merge(a, b)

    assert _loca_rows(res.text) == [
        ["BH01", " CP", "18/08/2020"],
        ["BH02", "CP", "25/12/2021"],
    ]
    found = laterite.validate(res.bytes).findings
    by_rule = found.group_by("rule").len()
    counts = dict(zip(by_rule["rule"].to_list(), by_rule["len"].to_list(), strict=True))
    assert counts["AGS Format Rule 8"] == 2, counts
    assert counts["AGS Format Rule 16"] == 1, counts


@pytest.mark.parametrize("mode", ["promote", "coerce", "widen", "round"])
def test_settling_one_column_leaves_every_other_value_as_given(mode):
    """A clash in LOCA_GL is settled as the mode says and reported; LOCA_NATE,
    which no file disagrees about, is written as given under every mode."""

    def two_cols(gl_type, row):
        return (
            _UNIT_M.replace(
                '"HEADING","LOCA_ID","LOCA_GL"',
                '"HEADING","LOCA_ID","LOCA_GL","LOCA_NATE"',
            )
            .replace('"UNIT","","m"', '"UNIT","","m","m"')
            .replace('"TYPE","ID","2DP"', f'"TYPE","ID","{gl_type}","1DP"')
            .replace('"DATA","BH01","10.00"', row)
        )

    a = two_cols("2DP", '"DATA","BH01","10.00","8.555"')
    b = two_cols("X" if mode == "coerce" else "1DP", '"DATA","BH02","12.5","12.55"')
    res = laterite.merge(a, b, on_type_clash=mode)

    settled = {
        "promote": ["10.00", "12.50"],
        "coerce": ["10.00", "12.50"],
        "widen": ["10.00", "12.5"],
        "round": ["10.0", "12.5"],
    }[mode]
    # Columns are written in dictionary order: LOCA_ID, LOCA_NATE, LOCA_GL.
    rows = _loca_rows(res.text)
    assert [r[2] for r in rows] == settled
    assert [r[1] for r in rows] == ["8.555", "12.55"]  # were 8.6 and 12.6
    assert [w["heading"] for w in res.warnings] == ["LOCA_GL"], res.warnings
    assert len(_rule8(res.bytes)) == 2


def test_round_takes_the_coarsest_precision_half_away_from_zero():
    fine = _UNIT_M.replace(
        '"DATA","BH01","10.00"', '"DATA","BH01","12.55"\r\n"DATA","BH02","-12.55"'
    )
    coarse = _UNIT_M.replace('"TYPE","ID","2DP"', '"TYPE","ID","1DP"').replace(
        '"DATA","BH01","10.00"', '"DATA","BH03","8.5"'
    )
    res = laterite.merge(fine, coarse, on_type_clash="round")
    assert '"TYPE","ID","1DP"' in res.text
    assert _loca_rows(res.text) == [
        ["BH01", "12.6"],
        ["BH02", "-12.6"],
        ["BH03", "8.5"],
    ]
    (note,) = [w for w in res.warnings if w["kind"] == "type_rounded"]
    assert "LOCA.LOCA_GL" in note["message"]
    assert "2 value(s) lost a non-zero digit" in note["message"]
    assert res.revisions == [], "rounding is not a row revision"


def test_round_refuses_a_clash_that_is_not_all_ndp():
    with pytest.raises(laterite.MergeConflictError) as exc:
        laterite.merge(_TYPED, _AS_TEXT, on_type_clash="round")
    assert "on_type_clash=round" in str(exc.value)
    assert "LOCA.LOCA_FDEP" in str(exc.value)


def test_a_column_widened_to_u_gains_its_type_row():
    """`2DP` + `5DP` widens to `U`, a code neither file declared: without a `U`
    row in the TYPE group the merged file would fail Rule 17."""
    catalogue = (
        '"GROUP","TYPE"\r\n"HEADING","TYPE_TYPE","TYPE_DESC"\r\n"UNIT","",""\r\n'
        '"TYPE","X","X"\r\n"DATA","ID","Identifier"\r\n"DATA","X","Text"\r\n'
        '"DATA","{ty}","Number"\r\n'
    )
    res = laterite.merge(
        _DP2 + catalogue.format(ty="2DP"),
        _DP5 + catalogue.format(ty="5DP"),
        on_type_clash="widen",
    )
    assert '"DATA","U","U"' in res.text

    def rule17(doc) -> int:
        found = laterite.validate(doc).findings
        return found.filter(found["rule"] == "AGS Format Rule 17").height

    assert rule17(res.bytes) == 0
    # The control: it is that row, and nothing else, keeping Rule 17 quiet.
    assert rule17(res.text.replace('"DATA","U","U"\r\n', "")) == 1


def test_a_typed_column_meeting_x_is_reported_as_absorbed():
    """One file declaring the heading `X` means a widen can only reach `X`, so
    merge says so — under its own kind, not `type_widened`. (`promote` reached
    this too until #1276; it now stops, pinned above.)"""
    typed = _UNIT_M.replace("LOCA_GL", "LOCA_FDEP").replace("10.00", "12.50")
    as_text = typed.replace('"TYPE","ID","2DP"', '"TYPE","ID","X"').replace(
        '"DATA","BH01","12.50"', '"DATA","BH03","about 9"'
    )
    res = laterite.merge(typed, as_text, on_type_clash="widen")

    assert '"TYPE","ID","X"' in res.text, "the merged type itself is unchanged"
    type_notes = [w for w in res.warnings if w["kind"].startswith("type_")]
    assert [w["kind"] for w in type_notes] == ["type_absorbed_by_x"], res.warnings
    assert type_notes[0]["group"] == "LOCA"
    assert type_notes[0]["heading"] == "LOCA_FDEP"
    for needle in ("LOCA_FDEP", "2DP", "X"):
        assert needle in type_notes[0]["message"]


def test_promote_never_demotes_whatever_the_argument_order():
    """`max` is the only lossless direction, so unlike a KEY conflict (where the
    later argument deliberately wins) the outcome cannot depend on order."""
    for label, (x, y) in {
        "coarse first": (_DP2, _DP5),
        "precise first": (_DP5, _DP2),
    }.items():
        res = laterite.merge(x, y, on_type_clash="promote")
        assert '"TYPE","ID","5DP"' in res.text, label
        values = {row[1] for row in _loca_rows(res.text)}
        assert "20.12345" in values, f"{label}: the precise value survives un-rounded"
        assert "10.00000" in values, f"{label}: the coarse value is padded"


def test_promote_lets_a_merged_row_still_content_hash_against_its_typed_source():
    """The property that motivates the mode. `_content_hash` canonicalises through
    the declared TYPE, so `10.00` hashes as a NUMBER under 2DP but as a STRING under
    U or X. A widened merge therefore stops value-matching its own inputs; a
    promoted one does not."""

    def bh01_hash(doc) -> str:
        loca = laterite.read(doc, content_hash=True, keys=True)["LOCA"]
        return next(
            h
            for i, h in zip(loca["LOCA_ID"], loca["_content_hash"], strict=True)
            if i == "BH01"
        )

    src_hash = bh01_hash(_DP2)

    promoted = laterite.merge(_DP2, _DP5, on_type_clash="promote")
    assert bh01_hash(promoted.bytes) == src_hash, (
        "10.00 (2DP) and 10.00000 (5DP) are the same number, so the promoted row "
        "still dedups against the typed delivery it came from"
    )

    widened = laterite.merge(_DP2, _DP5, on_type_clash="widen")
    assert bh01_hash(widened.bytes) != src_hash, (
        "the widen sharp edge, pinned: identical bytes, but U makes 10.00 a string "
        "where 2DP made it a number"
    )


def test_an_unknown_mode_is_rejected_by_name():
    with pytest.raises(laterite.Ags4Error) as exc:
        laterite.merge(_DP2, _DP5, on_type_clash="yolo")
    msg = str(exc.value)
    assert "yolo" in msg
    for mode in ("error", "promote", "coerce", "widen", "round"):
        assert mode in msg, f"the rejection must list {mode!r}: {msg}"


# --- the uvx launcher: the verb this CLI SHIPPED WITHOUT ---------------------
# `lat merge` landed in the native binary (laterite-dev#494) and never reached `laterite._cli`.
# No gate caught it: every cross-surface gate compared one hand-list against another
# hand-list, and both were equally wrong. The surface census (tools/gen_census.py)
# now diffs each launcher's OWN parser against clap's. These tests pin the verb's
# OUTPUT — the merged bytes and the `--json` wire summary — not just that it parses.


def test_cli_merge_writes_the_same_bytes_as_the_library(tmp_path, capsys):
    """`lat merge a b --out m` — the launcher is a thin face over `laterite.merge`."""
    from laterite import _cli

    a, b = tmp_path / "a.ags", tmp_path / "b.ags"
    a.write_text(_A)
    b.write_text(_B)
    out = tmp_path / "merged.ags"

    # `_B` re-types LOCA_NATE 2DP -> X, which is coerce's clash to settle; under
    # promote this fell back to X until #1276 and now stops (pinned below).
    assert (
        _cli.main(
            ["merge", str(a), str(b), "--out", str(out), "--on-type-clash", "coerce"]
        )
        == 0
    )
    capsys.readouterr()

    expected = laterite.merge(str(a), str(b), on_type_clash="coerce").bytes
    assert out.read_bytes() == expected, "the CLI must not reshape the merged document"


@pytest.mark.parametrize(
    ("mode", "kind"),
    [("coerce", "type_coerced"), ("widen", "type_absorbed_by_x")],
)
def test_cli_merge_settles_a_typed_vs_x_clash(tmp_path, capsys, mode, kind):
    from laterite import _cli

    a, b = tmp_path / "a.ags", tmp_path / "b.ags"
    a.write_text(_A)
    b.write_text(_B)
    out = tmp_path / "merged.ags"
    argv = ["merge", str(a), str(b), "--out", str(out), "--on-type-clash", mode]
    assert _cli.main(argv) == 0
    printed = capsys.readouterr().out
    assert f"[{kind}]" in printed and "LOCA.LOCA_NATE" in printed, printed


def test_cli_merge_promote_stops_instead_of_widening(tmp_path, capsys):
    """`promote` asked for numbers: a 2DP-vs-X clash exits 6 naming the column and
    writes nothing. It used to fall back to X with a warning (#1276)."""
    from laterite import _cli

    a, b = tmp_path / "a.ags", tmp_path / "b.ags"
    a.write_text(_A)
    b.write_text(_B)
    out = tmp_path / "merged.ags"
    argv = ["merge", str(a), str(b), "--out", str(out), "--on-type-clash", "promote"]
    assert _cli.main(argv) == 6
    err = capsys.readouterr().err
    assert "on_type_clash=promote" in err and "LOCA.LOCA_NATE" in err, err
    assert not out.exists()


def test_cli_merge_round_reports_how_many_values_lost_a_digit(tmp_path, capsys):
    from laterite import _cli

    a, b = tmp_path / "a.ags", tmp_path / "b.ags"
    a.write_text(_DP5)
    b.write_text(_DP2)
    out = tmp_path / "merged.ags"
    argv = ["merge", str(a), str(b), "--out", str(out), "--on-type-clash", "round"]
    assert _cli.main(argv) == 0
    assert "[type_rounded]" in capsys.readouterr().out
    assert '"DATA","BH02","20.12"' in out.read_text()


def test_cli_merge_json_uses_the_wire_spelling(tmp_path, capsys):
    """`--json` is a contract shared with the Rust binary and the npx launcher:
    `winner_file`, snake_case, whatever language rendered it."""
    import json

    from laterite import _cli

    a, b = tmp_path / "a.ags", tmp_path / "b.ags"
    a.write_text(_A)
    b.write_text(_B)
    out = tmp_path / "merged.ags"

    code = _cli.main(
        [
            "merge",
            str(a),
            str(b),
            "--out",
            str(out),
            "--on-type-clash",
            "coerce",
            "--json",
        ]
    )
    assert code == 0
    summary = json.loads(capsys.readouterr().out)

    assert summary["bytes"] == len(out.read_bytes())
    assert summary["revisions"], (
        "BH1's GL was revised 10.00 -> 11.50 — that is a revision"
    )
    for r in summary["revisions"]:
        assert "winner_file" in r and "winnerFile" not in r
        assert isinstance(r["winner_file"], int)


def test_cli_merge_refuses_a_type_clash_by_default(tmp_path, capsys):
    """Exit 6 (schema violation) — the shared exit-code scheme, same as the binary."""
    from laterite import _cli

    a, b = tmp_path / "a.ags", tmp_path / "b.ags"
    a.write_text(_A)
    b.write_text(_B)

    assert _cli.main(["merge", str(a), str(b), "--out", str(tmp_path / "m.ags")]) == 6
    err = capsys.readouterr().err
    assert "LOCA_NATE" in err, "the refusal must name the heading that clashed"
    for mode in ("promote", "widen"):
        assert mode in err, f"the refusal must offer {mode!r} as the way forward"


def test_cli_merge_requires_out_and_two_files(tmp_path, capsys):
    """`--out` is required, so a merge can never silently overwrite an input."""
    from laterite import _cli

    a, b = tmp_path / "a.ags", tmp_path / "b.ags"
    a.write_text(_A)
    b.write_text(_B)

    assert _cli.main(["merge", str(a), str(b)]) == 5  # no --out
    assert (
        _cli.main(["merge", str(a), "--out", str(tmp_path / "m.ags")]) == 5
    )  # one file
    capsys.readouterr()


def test_cli_merge_rejects_a_typod_mode(tmp_path, capsys):
    """A typo must be bad-args (5), NOT a silent fall-through to `error` — which
    would refuse the merge and read like a genuine type clash."""
    from laterite import _cli

    a, b = tmp_path / "a.ags", tmp_path / "b.ags"
    a.write_text(_A)
    b.write_text(_B)

    code = _cli.main(
        [
            "merge",
            str(a),
            str(b),
            "--out",
            str(tmp_path / "m.ags"),
            "--on-type-clash",
            "promot",
        ]
    )
    assert code == 5
    capsys.readouterr()


def test_a_stamp_description_and_remarks_reach_the_emitted_tran():
    """`TranStamp.description`/`.remarks` are emitted, and remarks APPEND on merge.

    Both were accepted by the dataclass and dropped on the way down: the Python
    layer marshalled five fields, and `TranStamp::from_parts` — the one seam
    every surface funnels through — had no parameter for either, so the engine's
    correct `synthesise_tran` was unreachable from here (#730). `remarks`
    contradicted its own documented behaviour outright.

    The append is the part worth pinning rather than the presence: merge's
    provenance note and the caller's remark are both true of the result, so
    dropping either would be wrong, and *replacing* the note is the failure that
    reads as success.
    """
    stamp = laterite.TranStamp(
        "3",
        "2026-03-05",
        "Consultant",
        "Client",
        "Final",
        description="WHAT-WAS-SENT",
        remarks="CALLER-REMARK",
    )
    text = laterite.merge(_A, _B, on_type_clash="widen", tran=stamp).text

    assert "WHAT-WAS-SENT" in text, "TRAN_DESC never reached the emitter"
    assert "CALLER-REMARK" in text, "TRAN_REM never reached the emitter"
    assert "Merged from" in text, (
        "the caller's remark REPLACED merge's provenance note instead of being "
        "appended to it — both are true of the merged file"
    )
    # Order matters: provenance first, then the caller's, in one cell.
    tran_row = next(
        ln
        for ln in text.splitlines()
        if ln.startswith('"DATA"') and "CALLER-REMARK" in ln
    )
    assert tran_row.index("Merged from") < tran_row.index("CALLER-REMARK")
    # #995: the record-link characters Rule 16 needs to split `B+D`.
    assert '"TRAN_DLIM","TRAN_RCON"' in text, "merge TRAN lacks TRAN_DLIM/RCON"


def test_on_build_remarks_are_verbatim_because_there_is_no_provenance_note():
    """The append is merge-specific; `build_ags4` has nothing to append to.

    Same field, same stamp, deliberately different behaviour — recorded because
    the docstring used to state the merge rule as though it were universal.
    """
    import polars as pl

    res = laterite.build_ags4(
        {"PROJ": pl.DataFrame({"PROJ_ID": ["P1"], "PROJ_NAME": ["Demo"]})},
        synthesise_metadata=True,
        tran=laterite.TranStamp(
            "1",
            "2026-03-05",
            "Producer",
            "Client",
            "Final",
            description="BUILD-DESC",
            remarks="BUILD-REM",
        ),
    )
    text = res.bytes.decode()
    assert "BUILD-DESC" in text
    assert "BUILD-REM" in text
    assert "Merged from" not in text, "a build has no inputs to have provenance about"


def test_a_heading_a_later_input_adds_is_merged_in_dictionary_order():
    """The #994 reproduction: two inputs that each validate clean, where the
    later one populates an optional heading the first did not. The union used
    to append it at the end, and the merged file failed Rule 7."""
    import polars as pl

    stamp = laterite.TranStamp(
        issue="1", date="2026-01-01", producer="A", recipient="B", status="Draft"
    )

    def build(loca: str, extra: dict) -> bytes:
        frames = [
            ("PROJ", pl.DataFrame({"PROJ_ID": ["P1"]})),
            ("LOCA", pl.DataFrame({"LOCA_ID": [loca], **extra})),
        ]
        out = laterite.build_ags4(
            frames, dict_version="4.2", synthesise_metadata=True, tran=stamp
        )
        assert out.findings == [], out.findings
        return out.bytes

    a = build("BH1", {"LOCA_FDEP": [10.0]})
    b = build("BH2", {"LOCA_TYPE": ["CP"], "LOCA_FDEP": [5.0]})
    m = laterite.merge(
        a,
        b,
        dict_version="4.2",
        tran=laterite.TranStamp(
            issue="2", date="2026-01-02", producer="A", recipient="B", status="Draft"
        ),
    )
    heading = next(ln for ln in m.text.splitlines() if ln.startswith('"HEADING","LOCA'))
    assert heading == '"HEADING","LOCA_ID","LOCA_TYPE","LOCA_FDEP"'
    rules = laterite.validate(m.bytes).findings["rule"].to_list()
    assert "AGS Format Rule 7" not in rules
