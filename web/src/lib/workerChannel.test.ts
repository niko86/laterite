import { describe, expect, it } from "vitest";
import {
  createChannel,
  EngineUnavailableError,
  errorKind,
  type OkReply,
} from "./workerChannel";
import type { WorkerReq, WorkerRes } from "./engineDispatch";

/** The engine protocol's successful replies — the harness drives the channel
 *  with the same wire type `validatorClient` does. */
type WorkerReply = OkReply<WorkerRes>;

// The channel's own behaviour, with a fake worker in place of a real one — the
// reason it is a module of its own (#357). What is under test here is the
// LIFECYCLE, not the protocol: when a worker is created, when its replies are
// correlated, and above all when it is dropped so the next request gets a fresh
// one. What a reply MEANS is `validatorClient`'s `settle`, injected below as a
// recorder.
//
// A dead engine that is never dropped is the failure this file exists for: the
// tab that needed it can report, but its retry posts into the same worker,
// re-reads the same settled rejection, and fails identically for ever. The
// browser half — that the retry really re-fetches, and that the other tabs
// carry on — is in web/e2e/app.spec.ts, which is the only place a real fetch
// can be blocked and released.

type Listener = (e: unknown) => void;

/** Just enough of a `Worker` to drive the channel: the two events it subscribes
 *  to, what it posted, and whether it was terminated. */
class FakeWorker {
  readonly posted: { msg: Record<string, unknown>; transfer?: unknown[] }[] =
    [];
  terminated = false;
  private readonly listeners = new Map<string, Set<Listener>>();

  addEventListener(type: string, fn: Listener): void {
    const set = this.listeners.get(type) ?? new Set<Listener>();
    set.add(fn);
    this.listeners.set(type, set);
  }

  removeEventListener(type: string, fn: Listener): void {
    this.listeners.get(type)?.delete(fn);
  }

  postMessage(msg: Record<string, unknown>, transfer?: unknown[]): void {
    this.posted.push({ msg, transfer });
  }

  terminate(): void {
    this.terminated = true;
  }

  /** Worker → main thread. */
  send(data: unknown): void {
    this.fire("message", { data });
  }

  /** The hard `error` event an unloadable or crashed worker fires. */
  crash(message: string): void {
    this.fire("error", { message });
  }

  private fire(type: string, e: unknown): void {
    // Copied: `onInit` removes itself while the set is being iterated.
    for (const fn of [...(this.listeners.get(type) ?? [])]) fn(e);
  }
}

interface TestPending {
  resolve: (v: unknown) => void;
  reject: (e: Error) => void;
}

/** A channel over fake workers, plus the spawn log and the replies `settle`
 *  was handed. Every test needs all three, and the casts belong in one place. */
function harness() {
  const spawned: FakeWorker[] = [];
  const settled: { msg: WorkerReply; p: TestPending }[] = [];
  const channel = createChannel<WorkerRes, WorkerReq, TestPending>(
    () => {
      const w = new FakeWorker();
      spawned.push(w);
      return w as unknown as Worker;
    },
    (msg, p) => settled.push({ msg, p }),
  );
  return {
    channel,
    spawned,
    settled,
    last: () => spawned[spawned.length - 1]!,
  };
}

/** A pending entry plus the promise it settles, so a test can await either
 *  outcome the way a caller in `validatorClient` does. */
function pending() {
  let entry!: TestPending;
  const promise = new Promise<unknown>((resolve, reject) => {
    entry = { resolve, reject };
  });
  return { entry, promise };
}

const VALIDATE = {
  kind: "validate",
  bytes: new ArrayBuffer(0),
  dict: null,
  includeFyi: true,
  encoding: "utf-8",
  maxFindingsPerRule: null,
} as const;

describe("createChannel", () => {
  it("spawns nothing until something asks", () => {
    const { channel, spawned } = harness();
    expect(channel.started()).toBe(false);
    expect(spawned).toHaveLength(0);

    channel.start();
    expect(channel.started()).toBe(true);
    expect(spawned).toHaveLength(1);
  });

  it("reuses one worker across start, ready and every post", () => {
    const { channel, spawned } = harness();
    channel.start();
    void channel.ready();
    channel.post(VALIDATE, new Uint8Array([1, 2]), pending().entry);
    channel.postBare({ kind: "arrowIpc", code: "LOCA" }, pending().entry);
    expect(spawned).toHaveLength(1);
  });

  it("correlates a reply to the request waiting on its id", async () => {
    const { channel, settled, last } = harness();
    const a = pending();
    const b = pending();
    channel.post(VALIDATE, new Uint8Array([1]), a.entry);
    channel.post(VALIDATE, new Uint8Array([2]), b.entry);

    const ids = last().posted.map((p) => p.msg.id as number);
    expect(new Set(ids).size).toBe(2); // ids are unique, and monotonic
    expect(ids[1]).toBe(ids[0]! + 1);

    last().send({ id: ids[1]!, ok: true, kind: "cert", json: "{}" });
    expect(settled).toHaveLength(1);
    expect(settled[0]!.p).toBe(b.entry);

    // The other request is still outstanding — a settled sibling doesn't
    // disturb it, and a second copy of the same reply finds nothing to settle.
    last().send({ id: ids[1]!, ok: true, kind: "cert", json: "{}" });
    expect(settled).toHaveLength(1);

    last().send({ id: ids[0]!, ok: false, error: "bad file" });
    await expect(a.promise).rejects.toThrow("bad file");
  });

  it("puts the engine's kind back on the error it rejects with", async () => {
    // A pane routes on `kind` (#1298), so it has to survive the worker hop.
    const { channel, last } = harness();
    const a = pending();
    const b = pending();
    channel.post(VALIDATE, new Uint8Array([1]), a.entry);
    channel.post(VALIDATE, new Uint8Array([2]), b.entry);
    const [ida, idb] = last().posted.map((p) => p.msg.id as number);

    last().send({ id: ida!, ok: false, error: "clash", kind: "type_conflict" });
    const e = await a.promise.catch((x: unknown) => x);
    expect(e).toBeInstanceOf(Error);
    expect(errorKind(e)).toBe("type_conflict");

    // A failure with no kind (not the engine's) rejects with none.
    last().send({ id: idb!, ok: false, error: "boom" });
    expect(errorKind(await b.promise.catch((x: unknown) => x))).toBeUndefined();
  });

  it("ignores a reply to an id nobody is waiting on", () => {
    const { channel, settled, last } = harness();
    channel.start();
    last().send({ id: 9999, ok: true, kind: "cert", json: "{}" });
    expect(settled).toHaveLength(0);
  });

  it("posts a COPY of the caller's bytes, and transfers that", () => {
    const { channel, last } = harness();
    const bytes = new Uint8Array([1, 2, 3]);
    channel.post(VALIDATE, bytes, pending().entry);

    const sent = last().posted[0]!;
    const copy = sent.msg.bytes as ArrayBuffer;
    expect(new Uint8Array(copy)).toEqual(bytes);
    expect(sent.transfer).toEqual([copy]);
    // The caller still owns its own buffer — the editor text and finding
    // snippets are decoded from it after the post.
    expect(bytes).toEqual(new Uint8Array([1, 2, 3]));
  });

  it("posts two independent copies for a dual-buffer request", () => {
    const { channel, last } = harness();
    const a = new Uint8Array([1]);
    const b = new Uint8Array([2]);
    channel.postDual(
      {
        kind: "revisionDiff",
        aBytes: new ArrayBuffer(0),
        bBytes: new ArrayBuffer(0),
        encoding: "utf-8",
        maxRowsPerGroup: null,
      },
      a,
      b,
      pending().entry,
    );

    const sent = last().posted[0]!;
    expect(new Uint8Array(sent.msg.aBytes as ArrayBuffer)).toEqual(a);
    expect(new Uint8Array(sent.msg.bBytes as ArrayBuffer)).toEqual(b);
    expect(sent.transfer).toEqual([sent.msg.aBytes, sent.msg.bBytes]);
  });

  it("posts a bare request with no transfer list", () => {
    const { channel, last } = harness();
    channel.postBare({ kind: "arrowIpc", code: "LOCA" }, pending().entry);
    expect(last().posted[0]!.transfer).toBeUndefined();
    expect(last().posted[0]!.msg.code).toBe("LOCA");
  });

  it("resolves ready when the engine comes up", async () => {
    const { channel, last } = harness();
    const ready = channel.ready();
    last().send({ type: "ready" });
    await expect(ready).resolves.toBeUndefined();
    expect(last().terminated).toBe(false);
  });

  it("retires the worker when its engine fails to load", async () => {
    const { channel, spawned, last } = harness();
    const ready = channel.ready();
    const inflight = pending();
    channel.post(VALIDATE, new Uint8Array([1]), inflight.entry);
    const dead = last();

    dead.send({ type: "initError", error: "TypeError: Failed to fetch" });

    // Reported, not hung — on the readiness promise AND on the request that was
    // waiting, both as the one error a retry can clear.
    await expect(ready).rejects.toThrow(EngineUnavailableError);
    await expect(inflight.promise).rejects.toThrow("Failed to fetch");
    await expect(inflight.promise).rejects.toBeInstanceOf(
      EngineUnavailableError,
    );
    expect(dead.terminated).toBe(true);
    expect(channel.started()).toBe(false);
    expect(spawned).toHaveLength(1);
  });

  it("gives the next request a FRESH worker after a failed load", async () => {
    const { channel, spawned, settled, last } = harness();
    const first = pending();
    channel.post(VALIDATE, new Uint8Array([1]), first.entry);
    last().send({ type: "initError", error: "Failed to fetch" });
    await expect(first.promise).rejects.toThrow(EngineUnavailableError);

    // The retry. Without the retirement this posts into the dead worker, which
    // has already replied to everything it will ever reply to, and the promise
    // never settles — the retry that can never succeed, however long ago the
    // cause was fixed.
    const retry = pending();
    channel.post(VALIDATE, new Uint8Array([1]), retry.entry);
    expect(spawned).toHaveLength(2);
    expect(last()).not.toBe(spawned[0]);

    last().send({ type: "ready" });
    const id = last().posted[0]!.msg.id as number;
    last().send({ id, ok: true, kind: "cert", json: "{}" });
    expect(settled).toHaveLength(1);
    expect(settled[0]!.p).toBe(retry.entry);
  });

  it("lets a retired worker's late replies fall on the floor", async () => {
    const { channel, settled, spawned } = harness();
    const first = pending();
    channel.post(VALIDATE, new Uint8Array([1]), first.entry);
    const dead = spawned[0]!;
    const deadId = dead.posted[0]!.msg.id as number;

    dead.send({ type: "initError", error: "Failed to fetch" });
    await expect(first.promise).rejects.toThrow(EngineUnavailableError);

    // The worker answers each queued op with its own `{ ok: false }` after the
    // initError. Those arrive to a table that has already been failed and
    // cleared, so they settle nothing twice.
    dead.send({ id: deadId, ok: false, error: "Failed to fetch" });
    expect(settled).toHaveLength(0);
  });

  it("fails the readiness promise when the worker dies without ever loading", async () => {
    const { channel, last } = harness();
    // The shape a stale chunk takes after a deploy: `error` fires and no
    // `initError` ever arrives, so this is the ONLY path that can settle
    // readiness. App reports a dead engine from it — an unsettled promise there
    // is a page that never reports and never warms.
    const ready = channel.ready();
    last().crash("Failed to load worker script");
    await expect(ready).rejects.toThrow(EngineUnavailableError);
    await expect(ready).rejects.toThrow("Failed to load worker script");
  });

  it("retires a crashed worker, not only its in-flight requests", async () => {
    const { channel, spawned, last } = harness();
    const inflight = pending();
    channel.post(VALIDATE, new Uint8Array([1]), inflight.entry);
    const dead = last();
    dead.crash("out of memory");

    await expect(inflight.promise).rejects.toThrow("out of memory");
    // The same error type as an engine that never loaded (#363). The causes
    // differ; what a user can do about them does not, because the worker is
    // gone either way and the next request starts a fresh one.
    await expect(inflight.promise).rejects.toBeInstanceOf(
      EngineUnavailableError,
    );
    expect(dead.terminated).toBe(true);
    expect(channel.started()).toBe(false);
    expect(spawned).toHaveLength(1);
  });

  it("gives the next request a FRESH worker after a crash", async () => {
    const { channel, spawned, settled, last } = harness();
    const first = pending();
    channel.post(VALIDATE, new Uint8Array([1]), first.entry);
    last().crash("out of memory");
    await expect(first.promise).rejects.toThrow("out of memory");

    // Without the retirement this posts into the crashed worker, which will
    // never reply — so it neither resolves nor rejects. That is the hang: the
    // requests in flight at crash time report, and everything after them waits
    // for ever with no error branch ever reached.
    const retry = pending();
    channel.post(VALIDATE, new Uint8Array([1]), retry.entry);
    expect(spawned).toHaveLength(2);

    last().send({ type: "ready" });
    const id = last().posted[0]!.msg.id as number;
    last().send({ id, ok: true, kind: "cert", json: "{}" });
    expect(settled).toHaveLength(1);
    expect(settled[0]!.p).toBe(retry.entry);
  });

  it("does not let a second crash take down the replacement worker", async () => {
    const { channel, spawned, settled } = harness();
    const first = pending();
    channel.post(VALIDATE, new Uint8Array([1]), first.entry);
    const dead = spawned[0]!;
    dead.crash("out of memory");
    await expect(first.promise).rejects.toThrow("out of memory");

    const retry = pending();
    channel.post(VALIDATE, new Uint8Array([1]), retry.entry);
    expect(spawned).toHaveLength(2);

    // `error` is not a once-only event, and the listener outlives the
    // retirement. A second one from the corpse must not drop the live worker —
    // which would silently double every subsequent engine download.
    dead.crash("out of memory");
    expect(channel.started()).toBe(true);

    const id = spawned[1]!.posted[0]!.msg.id as number;
    spawned[1]!.send({ id, ok: true, kind: "cert", json: "{}" });
    expect(settled).toHaveLength(1);
    expect(settled[0]!.p).toBe(retry.entry);
  });

  it("names a crash with no message", async () => {
    const { channel, last } = harness();
    const inflight = pending();
    channel.post(VALIDATE, new Uint8Array([1]), inflight.entry);
    last().crash("");
    await expect(inflight.promise).rejects.toThrow("engine worker crashed");
  });

  // The channel is generic over the wire protocol (#379): the constraint is the
  // four-arm envelope, and the engine protocol above is one instance of it.
  // This drives a SECOND, narrower instance — the transport protocol's shape —
  // through the same lifecycle, because "one consumer" is exactly the state the
  // un-pinning exists to leave behind. The scenario is #379's user story at
  // channel level: the copy this replaced kept a crashed worker's handle, so
  // the retry posted into the corpse and hung; here the retry must get a fresh
  // worker and complete.
  it("drives a second protocol: a transport-shaped crash retires, and the retry completes", async () => {
    type MiniRes =
      | { type: "ready" }
      | { type: "initError"; error: string }
      | { id: number; ok: true; kind: "locked"; bytes: ArrayBuffer }
      | { id: number; ok: false; error: string };
    type MiniReq = {
      id: number;
      kind: "lock";
      bytes: ArrayBuffer;
      passphrase: string;
    };
    interface MiniPending {
      resolve: (bytes: Uint8Array) => void;
      reject: (e: Error) => void;
    }

    const spawned: FakeWorker[] = [];
    const channel = createChannel<MiniRes, MiniReq, MiniPending>(
      () => {
        const w = new FakeWorker();
        spawned.push(w);
        return w as unknown as Worker;
      },
      (msg, p) => {
        p.resolve(new Uint8Array(msg.bytes));
      },
    );
    const req = {
      kind: "lock",
      bytes: new ArrayBuffer(0),
      passphrase: "pw",
    } as const;

    // First attempt: the worker dies mid-KDF. The request must REJECT — the
    // old transportClient got this half right.
    const first = new Promise<Uint8Array>((resolve, reject) => {
      channel.post(req, new Uint8Array([1, 2]), { resolve, reject });
    });
    spawned[0]!.crash("scrypt OOM");
    await expect(first).rejects.toThrow(EngineUnavailableError);
    expect(spawned[0]!.terminated).toBe(true);

    // The retry: the half it got wrong. A fresh worker, not the corpse — and
    // the reply settles through the narrow protocol's own types.
    const again = new Promise<Uint8Array>((resolve, reject) => {
      channel.post(req, new Uint8Array([3, 4]), { resolve, reject });
    });
    expect(spawned.length).toBe(2);
    expect(spawned[0]!.posted.length).toBe(1); // nothing more reached the corpse
    const id = spawned[1]!.posted[0]!.msg["id"] as number;
    spawned[1]!.send({
      id,
      ok: true,
      kind: "locked",
      bytes: new ArrayBuffer(2),
    });
    await expect(again).resolves.toEqual(new Uint8Array(2));
  });
});
