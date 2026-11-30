// What `sql()` / `at()` say when `@duckdb/node-api` is not installed.
//
// DuckDB is an OPTIONAL peer: `npm install laterite` does not bring it, so this
// is the first thing a new user of `sql()` meets, not a corner. What Node says
// on its own is "Cannot find package '@duckdb/node-api' imported from
// …/laterite/dist/…", which reads as a broken install of THIS package. The
// wrapper replaces it with the one thing the user needs — the command to run —
// and nothing checked that it still does.
//
// The peer is a devDependency here, so the only way to stand where that user
// stands is to make the import fail. Nothing of this package is mocked: the
// read, the handle and the translation under test are all real.
import { afterEach, describe, expect, it, vi } from "vitest";

const LOCA =
  '"GROUP","LOCA"\r\n' +
  '"HEADING","LOCA_ID","LOCA_GL"\r\n' +
  '"UNIT","","m"\r\n' +
  '"TYPE","ID","2DP"\r\n' +
  '"DATA","BH01","12.30"\r\n';

afterEach(() => {
  vi.resetModules();
  vi.doUnmock("@duckdb/node-api");
});

describe("with the optional DuckDB peer absent", () => {
  it("sql() and at() say what to install, as an Ags4Error", async () => {
    vi.doMock("@duckdb/node-api", () => {
      throw new Error("Cannot find package '@duckdb/node-api'");
    });
    const { Ags4Error, read } = await import("../ts/index");
    const ags = read(undefined, { text: LOCA });

    const viaSql = ags.sql("SELECT LOCA_ID FROM LOCA");
    await expect(viaSql).rejects.toThrow(Ags4Error);
    await expect(viaSql).rejects.toThrow("npm install @duckdb/node-api");

    const viaAt = ags.at("LOCA", ["BH01"]).table("LOCA");
    await expect(viaAt).rejects.toThrow("npm install @duckdb/node-api");
  });

  it("leaves everything that needs no engine working", async () => {
    // The point of the peer being optional: reading, typed tables and
    // validation must not care that it is missing. An import of the peer
    // hoisted to module load would fail right here, at `import("../ts/index")`
    // — for every user who never calls `sql()` at all.
    vi.doMock("@duckdb/node-api", () => {
      throw new Error("Cannot find package '@duckdb/node-api'");
    });
    const { read } = await import("../ts/index");
    const ags = read(undefined, { text: LOCA });

    expect(ags.groups).toEqual(["LOCA"]);
    expect(ags.table("LOCA").getChild("LOCA_GL")?.get(0)).toBe(12.3);
    expect(ags.validate().report?.count).toBeGreaterThan(0);
  });
});
