// what this shows: change one group and get the whole file back, every other group exactly as it was.
import { read } from "laterite";
import assert from "node:assert/strict";

// ABBR defines LOCA_TYPE "CP" twice (Rule 10a): .fix() leaves it, because
// which description to keep is your call. LOCA_GL is second in LOCA, out of
// dictionary order (Rule 7). ISPT_NPEN has a blank UNIT.
const source = [
  '"GROUP","PROJ"',
  '"HEADING","PROJ_ID","PROJ_NAME"',
  '"UNIT","",""',
  '"TYPE","ID","X"',
  '"DATA","DEMO-01","Demo site"',
  "",
  '"GROUP","TRAN"',
  '"HEADING","TRAN_ISNO","TRAN_DATE","TRAN_PROD","TRAN_STAT","TRAN_AGS","TRAN_RECV","TRAN_DLIM","TRAN_RCON"',
  '"UNIT","","yyyy-mm-dd","","","","","",""',
  '"TYPE","X","DT","X","X","X","X","X","X"',
  '"DATA","1","2026-06-24","Demo Producer","Draft","4.1.1","Demo Recipient","|","+"',
  "",
  '"GROUP","UNIT"',
  '"HEADING","UNIT_UNIT","UNIT_DESC"',
  '"UNIT","",""',
  '"TYPE","X","X"',
  '"DATA","m","metres"',
  '"DATA","yyyy-mm-dd","date"',
  "",
  '"GROUP","TYPE"',
  '"HEADING","TYPE_TYPE","TYPE_DESC"',
  '"UNIT","",""',
  '"TYPE","X","X"',
  '"DATA","ID","Unique id"',
  '"DATA","X","Text"',
  '"DATA","PA","Abbreviation"',
  '"DATA","0DP","0 dp"',
  '"DATA","1DP","1 dp"',
  '"DATA","2DP","2 dp"',
  '"DATA","DT","Date"',
  "",
  '"GROUP","ABBR"',
  '"HEADING","ABBR_HDNG","ABBR_CODE","ABBR_DESC"',
  '"UNIT","","",""',
  '"TYPE","X","X","X"',
  '"DATA","LOCA_TYPE","CP","Cable percussion boring"',
  '"DATA","LOCA_TYPE","CP","Cable percussion"',
  '"DATA","LOCA_TYPE","RC","Rotary cored borehole"',
  "",
  '"GROUP","LOCA"',
  '"HEADING","LOCA_ID","LOCA_GL","LOCA_TYPE","LOCA_NATE","LOCA_NATN"',
  '"UNIT","","m","","m","m"',
  '"TYPE","ID","1DP","PA","1DP","1DP"',
  '"DATA","BH01","23.7","CP","451105.8","161993.3"',
  '"DATA","BH02","32.5","RC","451235.2","161989.7"',
  "",
  '"GROUP","ISPT"',
  '"HEADING","LOCA_ID","ISPT_TOP","ISPT_NPEN","ISPT_NVAL"',
  '"UNIT","","m","",""',
  '"TYPE","ID","2DP","0DP","0DP"',
  '"DATA","BH01","1.50","300","12"',
  "",
].join("\r\n");

const ags = read(undefined, { text: source });
const rules = (handle) => Object.keys(handle.validate().report.byRule()).sort();
console.log("to do:", rules(ags));

// The one edit: keep the first description given for each code.
const seen = new Set();
const abbr = ags
  .table("ABBR")
  .toArray()
  .map((row) => row.toJSON())
  .filter((row) => {
    const key = `${row.ABBR_HDNG}|${row.ABBR_CODE}`;
    if (seen.has(key)) return false;
    seen.add(key);
    return true;
  });
let edited = ags.withGroup("ABBR", abbr);
console.log(
  "ABBR rows:",
  ags.table("ABBR").numRows,
  "->",
  edited.table("ABBR").numRows,
);
console.log("after the edit:", rules(edited));

// Every group you did not pass is the source's own text, byte for byte.
const section = (text, group) => {
  const start = text.indexOf(`"GROUP","${group}"`);
  const end = text.indexOf('"GROUP"', start + 1);
  return text.slice(start, end < 0 ? undefined : end);
};
for (const g of ags.groups) {
  if (g !== "ABBR") assert.equal(section(edited.text, g), section(ags.text, g));
}
assert.deepEqual(rules(edited), ["AGS Format Rule 7"]);

// Pass LOCA back as it is and it is written in dictionary order, keeping the
// file's own UNIT and TYPE rows: LOCA_GL moves to the end and stays 1DP.
edited = edited.withGroup("LOCA", edited.table("LOCA"));
console.log("LOCA headings:", edited.headings("LOCA").join(" "));
console.log("findings now:", edited.validate().report.count);
assert.equal(edited.headings("LOCA").at(-1), "LOCA_GL");
assert.deepEqual(edited.types("LOCA"), ["ID", "PA", "1DP", "1DP", "1DP"]);
assert.equal(edited.report.count, 0);

// A blank UNIT stays blank; units: "dictionary" fills it, an object sets it.
const filled = edited.withGroup("ISPT", edited.table("ISPT"), {
  units: "dictionary",
});
console.log(
  "ISPT units:",
  JSON.stringify(edited.units("ISPT")),
  "->",
  JSON.stringify(filled.units("ISPT")),
);
assert.deepEqual(edited.units("ISPT"), ["", "m", "", ""]);
assert.deepEqual(filled.units("ISPT"), ["", "m", "mm", ""]);
const byHand = edited.withGroup("ISPT", edited.table("ISPT"), {
  units: { ISPT_NPEN: "blows" },
});
assert.deepEqual(byHand.units("ISPT"), ["", "m", "blows", ""]);
