"""`Report.findings["data_row"]` counts from 1 (#1459).

A group's first DATA row is 1, as `line` counts from 1; `field_index` stays
0-based. The file is written out literally, so the expected values are counted
off the text, not computed by the code under test.
"""

from __future__ import annotations

import laterite

_SRC = (
    '"GROUP","PROJ"\r\n'  # 1
    '"HEADING","PROJ_ID"\r\n'  # 2
    '"UNIT",""\r\n'  # 3
    '"TYPE","ID"\r\n'  # 4
    '"DATA","P"\r\n'  # 5
    "\r\n"  # 6
    '"GROUP","LNMC"\r\n'  # 7
    '"HEADING","LOCA_ID","LNMC_TEMP","LNMC_MC"\r\n'  # 8
    '"UNIT","","DegC","%"\r\n'  # 9
    '"TYPE","ID","0DP","2DP"\r\n'  # 10
    '"DATA","BH1","20","1.5"\r\n'  # 11, LNMC data row 1
    '"DATA","BH1","20","1,5"\r\n'  # 12, LNMC data row 2: `1,5` is no 2DP
)


def test_a_finding_on_the_second_data_row_has_data_row_2():
    frame = laterite.validate(text=_SRC).findings
    cell = frame.filter(frame["line"] == 12).select(
        "heading", "field_index", "data_row"
    )
    # LNMC_MC is the third heading (0-based 2); line 12 is LNMC's second DATA row.
    assert cell.rows() == [("LNMC_MC", 2, 2)]
