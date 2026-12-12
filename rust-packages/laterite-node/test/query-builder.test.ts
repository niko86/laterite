// The single-result query, `pipe` and `register` on Node (#1444): Python's
// `AgsQuery` builder, from the same rules. Requires the optional
// @duckdb/node-api peer (a devDependency here).
import {
  type DataType,
  DateDay,
  DateMillisecond,
  Decimal,
  Float32,
  Float64,
  Int8,
  Int16,
  Int32,
  Int64,
  makeData,
  makeVector,
  Table,
  tableFromArrays,
  TimeMicrosecond,
  TimeMillisecond,
  TimeNanosecond,
  TimeSecond,
  Uint8,
  Uint16,
  Uint32,
  Uint64,
  type Vector,
  vectorFromArray,
} from "apache-arrow";
import { describe, expect, it, vi } from "vitest";
import {
  Ags4Error,
  AgsQuery,
  AgsSubset,
  type Ags4File,
  read,
} from "../ts/index";
import { Reading } from "../ts/native";

vi.setConfig({ testTimeout: 60_000 });

const AGS =
  '"GROUP","LOCA"\r\n' +
  '"HEADING","LOCA_ID","LOCA_GL"\r\n' +
  '"UNIT","","m"\r\n' +
  '"TYPE","ID","2DP"\r\n' +
  '"DATA","BH01","12.30"\r\n' +
  '"DATA","BH02","8.10"\r\n' +
  '"DATA","BH03","15.00"\r\n' +
  '"GROUP","SAMP"\r\n' +
  '"HEADING","LOCA_ID","SAMP_ID","SAMP_TOP"\r\n' +
  '"UNIT","","","m"\r\n' +
  '"TYPE","ID","ID","2DP"\r\n' +
  '"DATA","BH01","S1","1.50"\r\n' +
  '"DATA","BH01","S2","3.00"\r\n' +
  '"DATA","BH02","S3","2.00"\r\n' +
  '"DATA","BH03","S4","0.50"\r\n' +
  '"GROUP","GEOL"\r\n' +
  '"HEADING","LOCA_ID","GEOL_TOP","GEOL_BASE"\r\n' +
  '"UNIT","","m","m"\r\n' +
  '"TYPE","ID","2DP","2DP"\r\n' +
  '"DATA","BH01","0.00","1.00"\r\n';

const JOIN = "SELECT * FROM SAMP JOIN LOCA USING (LOCA_ID)";

describe("query() → filter() → select() → frame()", () => {
  it("runs the base and hands back rows", async () => {
    using ags = read(undefined, { text: AGS });
    const rows = await ags.query("SELECT LOCA_ID FROM LOCA").frame();
    expect(rows.map((r) => r.LOCA_ID)).toEqual(["BH01", "BH02", "BH03"]);
  });

  it("filters, projects and narrows by at() over a join", async () => {
    using ags = read(undefined, { text: AGS });
    const rows = await ags
      .query(JOIN)
      .filter("LOCA_GL > 10")
      .select("SAMP_ID", "LOCA_GL")
      .at("LOCA", ["BH01", "BH02"])
      .frame();
    expect(rows).toEqual([
      { SAMP_ID: "S1", LOCA_GL: 12.3 },
      { SAMP_ID: "S2", LOCA_GL: 12.3 },
    ]);
  });

  it("ANDs several filters", async () => {
    using ags = read(undefined, { text: AGS });
    const rows = await ags
      .query(JOIN)
      .filter("LOCA_GL > 10")
      .filter("SAMP_TOP < 1")
      .select("SAMP_ID")
      .frame();
    expect(rows).toEqual([{ SAMP_ID: "S4" }]);
  });

  it("is immutable: each step returns a new query", async () => {
    using ags = read(undefined, { text: AGS });
    const base = ags.query("SELECT LOCA_ID FROM LOCA");
    const narrowed = base.filter("LOCA_ID = 'BH02'");
    expect(narrowed).not.toBe(base);
    expect(await base.frame()).toHaveLength(3);
    expect(await narrowed.frame()).toHaveLength(1);
  });

  it("gives an arrow Table with { arrow: true }", async () => {
    using ags = read(undefined, { text: AGS });
    const table: Table = await ags
      .query("SELECT LOCA_ID, LOCA_GL FROM LOCA")
      .filter("LOCA_ID = 'BH03'")
      .frame({ arrow: true });
    expect(table.numRows).toBe(1);
    expect(table.getChild("LOCA_GL")?.get(0)).toBe(15);
  });

  it("refuses a fan-out accessor on a single-result query", async () => {
    using ags = read(undefined, { text: AGS });
    const q = ags.at("LOCA", ["BH01"]).filter("LOCA_GL > 1");
    expect(() => q.groups).toThrow(TypeError);
    await expect(q.table("SAMP")).rejects.toThrow(
      /build a single-result query — finish with frame\(\)/,
    );
  });

  it("refuses a frame with no base", async () => {
    using ags = read(undefined, { text: AGS });
    await expect(ags.at("LOCA", ["BH01"]).frame()).rejects.toThrow(
      /^no base to run — start a single-result query with query\(/,
    );
  });
});

describe("one AgsQuery type", () => {
  it("is what at() and query() both return", () => {
    using ags = read(undefined, { text: AGS });
    expect(ags.at("LOCA", ["BH01"])).toBeInstanceOf(AgsQuery);
    expect(ags.query("SELECT 1")).toBeInstanceOf(AgsQuery);
  });

  // The deprecated name is the subject here, so using it is the point.
  /* eslint-disable @typescript-eslint/no-deprecated */
  it("keeps AgsSubset as an alias", () => {
    using ags = read(undefined, { text: AGS });
    const sub: AgsSubset = ags.at("LOCA", ["BH01"]);
    expect(sub).toBeInstanceOf(AgsSubset);
    expect(AgsSubset).toBe(AgsQuery);
  });
  /* eslint-enable @typescript-eslint/no-deprecated */

  it("at() stays synchronous", () => {
    using ags = read(undefined, { text: AGS });
    const q = ags.at("LOCA", ["BH01"]);
    expect(q).not.toBeInstanceOf(Promise);
    expect(q.groups).toEqual(["LOCA", "SAMP", "GEOL"]);
  });
});

describe("pipe()", () => {
  it("applies a step to a file and to a query", async () => {
    using ags = read(undefined, { text: AGS });
    const count = (f: Ags4File, code: string) => f.headings(code).length;
    expect(ags.pipe(count, "SAMP")).toBe(3);
    const rows = await ags
      .query("SELECT LOCA_ID FROM LOCA")
      .pipe((q: AgsQuery, id: string) => q.filter(`LOCA_ID = '${id}'`), "BH02")
      .frame();
    expect(rows).toEqual([{ LOCA_ID: "BH02" }]);
  });
});

describe("register()", () => {
  it("joins row objects, each column typed by its first non-null value", async () => {
    using ags = read(undefined, { text: AGS });
    await ags.register("mine", [
      { LOCA_ID: "BH01", depth: null, n: 5n, ok: true, at: new Date(0) },
      { LOCA_ID: "BH02", depth: 2.5, n: null, ok: null, at: null },
    ]);
    const types = await ags.sql(
      "SELECT column_name, data_type FROM information_schema.columns " +
        "WHERE table_name = 'mine' ORDER BY ordinal_position",
    );
    expect(types.map((r) => r.data_type)).toEqual([
      "VARCHAR",
      "DOUBLE",
      "BIGINT",
      "BOOLEAN",
      "TIMESTAMP",
    ]);
    const rows = await ags.sql(
      "SELECT LOCA_GL, depth FROM mine JOIN LOCA USING (LOCA_ID) ORDER BY LOCA_ID",
    );
    expect(rows).toEqual([
      { LOCA_GL: 12.3, depth: null },
      { LOCA_GL: 8.1, depth: 2.5 },
    ]);
  });

  it("joins an arrow Table, typed by its schema", async () => {
    using ags = read(undefined, { text: AGS });
    await ags.register(
      "mine",
      tableFromArrays({
        LOCA_ID: ["BH03"],
        weight: new Float64Array([1.5]),
      }),
    );
    const rows = await ags
      .query("SELECT LOCA_GL, weight FROM mine JOIN LOCA USING (LOCA_ID)")
      .frame();
    expect(rows).toEqual([{ LOCA_GL: 15, weight: 1.5 }]);
  });

  it("types each Arrow column as DuckDB's own Arrow scan does", async () => {
    const col = (type: DataType, data: ArrayLike<unknown>) =>
      makeVector(
        makeData({ type, length: 1, nullCount: 0, data } as never),
      ) as Vector;
    const table = new Table({
      i8: vectorFromArray([-3], new Int8()),
      i16: vectorFromArray([-300], new Int16()),
      i32: vectorFromArray([-70000], new Int32()),
      i64: vectorFromArray([-(2n ** 40n)], new Int64()),
      u8: vectorFromArray([255], new Uint8()),
      u16: vectorFromArray([65535], new Uint16()),
      u32: vectorFromArray([4294967295], new Uint32()),
      u64: vectorFromArray([2n ** 64n - 1n], new Uint64()),
      f32: vectorFromArray([1.5], new Float32()),
      f64: vectorFromArray([2.25], new Float64()),
      d32: vectorFromArray([new Date(86_400_000)], new DateDay()),
      d64: vectorFromArray([new Date(2 * 86_400_000)], new DateMillisecond()),
      // 12.34 at DECIMAL(10,2): the unscaled value in four words.
      dec: col(new Decimal(2, 10, 128), new Uint32Array([1234, 0, 0, 0])),
      t32s: col(new TimeSecond(), new Int32Array([3661])),
      t32ms: col(new TimeMillisecond(), new Int32Array([3661500])),
      t64us: col(new TimeMicrosecond(), new BigInt64Array([3661000123n])),
      t64ns: col(new TimeNanosecond(), new BigInt64Array([3661000123456n])),
    });
    using ags = read(undefined, { text: AGS });
    await ags.register("typed", table);
    const types = await ags.sql(
      "SELECT column_name, data_type FROM information_schema.columns " +
        "WHERE table_name = 'typed' ORDER BY ordinal_position",
    );
    expect(
      Object.fromEntries(types.map((r) => [r.column_name, r.data_type])),
    ).toEqual({
      i8: "TINYINT",
      i16: "SMALLINT",
      i32: "INTEGER",
      i64: "BIGINT",
      u8: "UTINYINT",
      u16: "USMALLINT",
      u32: "UINTEGER",
      u64: "UBIGINT",
      f32: "FLOAT",
      f64: "DOUBLE",
      d32: "DATE",
      d64: "DATE",
      dec: "DECIMAL(10,2)",
      t32s: "TIME",
      t32ms: "TIME",
      t64us: "TIME",
      t64ns: "TIME",
    });
    const names = table.schema.fields.map((f) => f.name);
    const [row] = await ags.sql(
      `SELECT ${names.map((n) => `CAST(${n} AS VARCHAR) AS ${n}`).join(", ")} FROM typed`,
    );
    expect(row).toEqual({
      i8: "-3",
      i16: "-300",
      i32: "-70000",
      i64: String(-(2n ** 40n)),
      u8: "255",
      u16: "65535",
      u32: "4294967295",
      u64: String(2n ** 64n - 1n),
      f32: "1.5",
      f64: "2.25",
      d32: "1970-01-02",
      d64: "1970-01-03",
      dec: "12.34",
      t32s: "01:01:01",
      t32ms: "01:01:01.5",
      t64us: "01:01:01.000123",
      t64ns: "01:01:01.000123",
    });
  });

  it("keeps a negative decimal's sign", async () => {
    const dec = makeVector(
      makeData({
        type: new Decimal(2, 10, 128),
        length: 1,
        nullCount: 0,
        data: new Uint32Array([0xfffffffb, 0xffffffff, 0xffffffff, 0xffffffff]),
      }),
    );
    using ags = read(undefined, { text: AGS });
    await ags.register("neg", new Table({ dec }));
    const [row] = await ags.sql("SELECT CAST(dec AS VARCHAR) AS dec FROM neg");
    expect(row).toEqual({ dec: "-0.05" });
  });
});

describe("only the groups a statement names are loaded", () => {
  /** The groups a call built a table of, to load into the engine. */
  const loaded = async (run: () => Promise<unknown>): Promise<string[]> => {
    const built = vi.spyOn(Reading.prototype, "tableIpc");
    await run();
    const codes = built.mock.calls.map((c) => c[0]);
    built.mockRestore();
    return codes.sort();
  };

  it("loads one group for a statement naming one", async () => {
    using ags = read(undefined, { text: AGS });
    expect(await loaded(() => ags.sql("SELECT * FROM LOCA"))).toEqual(["LOCA"]);
  });

  it("loads what a query's base and filters name, and nothing for at()", async () => {
    using ags = read(undefined, { text: AGS });
    // `JOIN … USING` is a statement the client's reader refuses.
    const q = ags
      .query(
        "SELECT s.LOCA_ID, s.SAMP_ID, l.LOCA_GL FROM SAMP s JOIN LOCA l ON s.LOCA_ID = l.LOCA_ID",
      )
      .at("LOCA", ["BH01"]);
    expect(await loaded(() => q.frame())).toEqual(["LOCA", "SAMP"]);
  });

  it("loads every group for a statement the client cannot read", async () => {
    using ags = read(undefined, { text: AGS });
    expect(await loaded(() => ags.sql("SHOW TABLES"))).toEqual([
      "GEOL",
      "LOCA",
      "SAMP",
    ]);
  });
});

describe("at() on Node answers as Python's", () => {
  it("counts 1, 1n, 1.0 and true as one value", () => {
    using ags = read(undefined, { text: AGS });
    const warn = vi.spyOn(process, "emitWarning").mockImplementation(() => {});
    ags.at("LOCA", [1, 1n, 1.0, true, "BH01"]);
    expect(warn.mock.calls.map((c) => c[0])).toEqual([
      'at("LOCA", …): 1 of 2 values matched no row in any group carrying ' +
        "LOCA_ID: 1",
    ]);
    warn.mockRestore();
  });

  it("refuses an unknown key in Ags4Error", () => {
    using ags = read(undefined, { text: AGS });
    expect(() => ags.at("NOPE", ["x"])).toThrow(Ags4Error);
  });
});

describe("a base the caller writes", () => {
  // Columns the engine types, not the file: the engine compares, as in Python.
  const INTS =
    "SELECT * FROM (VALUES (1::INTEGER), (2::INTEGER), (3::INTEGER)) t(LOCA_ID)";

  it("compares numbers and booleans with an INTEGER column in the engine", async () => {
    using ags = read(undefined, { text: AGS });
    const warn = vi.spyOn(process, "emitWarning").mockImplementation(() => {});
    expect(await ags.query(INTS).at("LOCA", [1, 2.0, 2.5]).frame()).toEqual([
      { LOCA_ID: 1 },
      { LOCA_ID: 2 },
    ]);
    expect(await ags.query(INTS).at("LOCA", [true]).frame()).toEqual([
      { LOCA_ID: 1 },
    ]);
    warn.mockRestore();
  });

  it("compares text with a DATE column in the engine", async () => {
    using ags = read(undefined, { text: AGS });
    const warn = vi.spyOn(process, "emitWarning").mockImplementation(() => {});
    const dates =
      "SELECT * FROM (VALUES (DATE '2020-01-01'), (DATE '2020-01-02')) t(LOCA_ID)";
    const rows = await ags.query(dates).at("LOCA", ["2020-01-02"]).frame();
    expect(rows).toHaveLength(1);
    warn.mockRestore();
  });

  it("is replaced by a second query()", async () => {
    using ags = read(undefined, { text: AGS });
    const rows = await ags
      .query("SELECT LOCA_ID FROM LOCA")
      .query("SELECT SAMP_ID FROM SAMP")
      .frame();
    expect(rows.map((r) => r.SAMP_ID)).toEqual(["S1", "S2", "S3", "S4"]);
  });

  it("is named in the query's summary", () => {
    using ags = read(undefined, { text: AGS });
    expect(
      String(
        ags
          .query(INTS)
          .at("LOCA", ["BH01"])
          .filter("LOCA_ID > 0")
          .select("LOCA_ID"),
      ),
    ).toBe(
      `<AgsQuery at[LOCA_ID in ["BH01"]] query=${JSON.stringify(INTS)} ` +
        'filter[LOCA_ID > 0] select["LOCA_ID"]>',
    );
    expect(String(ags.at("LOCA", ["BH01"], { by: "_id" }))).toBe(
      '<AgsQuery at[LOCA._id in ["BH01"]]>',
    );
  });
});
