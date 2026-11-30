import {
  For,
  Show,
  createEffect,
  createMemo,
  type Component,
  type JSX,
} from "solid-js";
import { createVirtualizer } from "@tanstack/solid-virtual";
import type { Fix, SpanEdit } from "../../lib/validator";
import type { Severity } from "./FilterBar";
import { shortRule, ruleAnchor } from "../../lib/rules";
import {
  ArmedButton,
  Chip,
  type ChipTone,
  type ChipVariant,
} from "@shared/components";

import { highlightSpan, SEVERITY_CHIP } from "./FindingsView";
import { fixBlock, alignBlock, type AlignedRow } from "../../lib/agsline";
import { fixHighlight, removesLine } from "../../lib/fixpreview";

// A fix wears the SAME chip as the finding it resolves — the map is imported,
// not copied, so the two cannot drift. Until #412 these were three tints of one
// form here, so the tiers were told apart by colour ALONE, while the findings
// list next door had already moved to form (#404). `unlabelled` is the fourth
// state: no severity is known — the labelling report is in flight, or never
// answered (#412), or (unreachable, #430) ran without raising the fix's rule.
// One chip for all three; see lib/fixSeverity for why none of them is guessed.
const chipFor = (
  s: Severity | undefined,
): { tone: ChipTone; variant: ChipVariant } =>
  s ? SEVERITY_CHIP[s] : { tone: "muted", variant: "outline" };

/** A fix key the parent's selected-set keys off. There's at most one fix
 *  of a byte-level kind, and per-line in-line fixes, so kind+rule+line+
 *  first-span uniquely identifies one (stable across recomputes for the
 *  same file). */
export function fixKey(f: Fix): string {
  const e = f.edits[0];
  const span = e ? `${e.line}:${e.start}-${e.end}` : "doc";
  return `${f.kind}|${f.rule}|${f.line ?? "-"}|${span}`;
}

/** Splice `replacement` into the [start, end) char range of `raw`,
 *  returning the AFTER line with the replacement region highlighted.
 *  Code-point correct (via Array.from), matching the engine's slicing. */
function afterLine(raw: string, edit: SpanEdit): JSX.Element {
  const cps = Array.from(raw);
  const s = Math.max(0, Math.min(edit.start, cps.length));
  const e = Math.max(s, Math.min(edit.end, cps.length));
  const repl = Array.from(edit.replacement);
  const before = cps.slice(0, s).join("");
  const after = cps.slice(e).join("");
  return (
    <>
      {before}
      <span class="rounded-sm bg-ok text-surface">{repl.join("")}</span>
      {after}
    </>
  );
}

/** Per-edit before/after diff for one in-line fix. */
const EditDiff: Component<{ edit: SpanEdit; lines: () => string[] }> = (
  props,
) => {
  const raw = createMemo(() => props.lines()[props.edit.line - 1] ?? "");
  return (
    <div class="mt-1 space-y-0.5">
      <div class="flex items-start gap-2">
        <span class="select-none text-xs text-err">−</span>
        <span class="min-w-0 break-all">
          {highlightSpan(raw(), props.edit.start, props.edit.end)}
        </span>
      </div>
      {/* A removed line has no after: an empty `+` row would read as
          "replaced with a blank line". */}
      <Show when={!removesLine(props.edit)}>
        <div class="flex items-start gap-2">
          <span class="select-none text-xs text-ok">+</span>
          <span class="min-w-0 break-all">{afterLine(raw(), props.edit)}</span>
        </div>
      </Show>
    </div>
  );
};

const GUTTER = "mr-2 inline-block w-10 select-none text-right text-fg-dim";

/** Render one aligned fix-preview row: a before (`del`) / after (`ins`) pair
 *  inside the enclosing GROUP block. The changed cell highlights the EXACT
 *  changed character(s) (cell-relative span), not the whole cell — so a
 *  one-char edit in a long text field is pinpointed. `delHl`/`insHl` are the
 *  [start,end) ranges within the changed cell for the del / ins variant. */
function fixRow(
  row: AlignedRow,
  changedCol: number,
  delHl: [number, number] | null,
  insHl: [number, number] | null,
  appendFrom: number | null,
): JSX.Element {
  if (row.ellipsis !== undefined) {
    return (
      <div class="min-w-max">
        <span class={GUTTER}>⋯</span>
        <span class="select-none text-fg-faint italic">
          {row.ellipsis} more data row{row.ellipsis === 1 ? "" : "s"}
        </span>
      </div>
    );
  }
  const band =
    row.variant === "del"
      ? "bg-err-quiet"
      : row.variant === "ins"
        ? "bg-ok-quiet"
        : "";
  const mark = row.variant === "del" ? "−" : row.variant === "ins" ? "+" : " ";
  const hl =
    row.variant === "del" ? delHl : row.variant === "ins" ? insHl : null;
  return (
    <div class={`min-w-max ${band}`}>
      <span class={GUTTER}>{row.n}</span>
      <span class="mr-2 select-none text-fg-faint">{mark}</span>
      <For each={row.cells}>
        {(c, i) => {
          // <For> over positional cells (stable index); hl/changedCol/appendFrom
          // are constant for this render, so these i() once-reads stay correct.
          /* eslint-disable solid/reactivity */
          if (hl && i() === changedCol)
            return highlightSpan(c.padded, hl[0], hl[1]);
          // Row-padding appends whole new cells (no original to sub-span) —
          // highlight them wholesale on the ins side so the additions are visible.
          if (row.variant === "ins" && appendFrom !== null && i() >= appendFrom)
            return (
              <span class="rounded-sm bg-ok text-surface">{c.padded}</span>
            );
          /* eslint-enable solid/reactivity */
          return c.padded;
        }}
      </For>
    </div>
  );
}

/** Per-edit diff shown as the aligned enclosing GROUP block (headers + nearby
 *  data rows for column context, the changed row as a del/ins pair). Falls
 *  back to the single-line {@link EditDiff} when there's no enclosing GROUP
 *  block (so the edit still previews). */
const FixBlockDiff: Component<{ edit: SpanEdit; lines: () => string[] }> = (
  props,
) => {
  // All preview geometry (spliced AFTER line, changed field, cell-relative
  // del/ins highlight spans, append flag) in one unit-tested pure helper.
  const hl = createMemo(() =>
    fixHighlight(props.lines()[props.edit.line - 1] ?? "", props.edit),
  );
  const aligned = createMemo(() => {
    const block = fixBlock(
      props.lines(),
      props.edit.line,
      hl().removesLine ? null : hl().after,
    );
    return block ? alignBlock(block) : null;
  });
  return (
    <Show
      when={aligned()}
      fallback={<EditDiff edit={props.edit} lines={props.lines} />}
    >
      {(ab) => (
        <For each={ab().rows}>
          {(row) =>
            fixRow(
              row,
              hl().changedCol,
              hl().delHl,
              hl().insHl,
              hl().appendFrom,
            )
          }
        </For>
      )}
    </Show>
  );
};

/** Apply Fixes panel: lists every computed safe fix with a checkbox +
 *  per-fix diff preview, an "Apply selected" button (re-validation +
 *  re-compute happen reactively since the parent's report/fixes memos
 *  derive from bytes), and an "Export" download. */
export const FixesPanel: Component<{
  fixes: () => Fix[];
  text: () => string;
  /** the selected-fix keys (see fixKey); a fix is applied iff selected. */
  selected: () => Set<string>;
  onToggle: (key: string) => void;
  onApply: (fixes: Fix[]) => void;
  /** When true, preview each fix as its aligned enclosing GROUP block. */
  aligned?: () => boolean;
  /** Optional: the severity of the finding each fix resolves → renders a badge
   *  so it's clear a fix touches an FYI-only finding (hidden on Validate).
   *  Returns `undefined` whenever no label is known — no report yet, no report
   *  at all (#412), or a rule the report never raised (#430). The fix stands,
   *  its label doesn't, and the badge says so rather than guessing. */
  severityOf?: (f: Fix) => Severity | undefined;
}> = (props) => {
  const lines = createMemo(() => props.text().split(/\r?\n/));

  // Order by anchor line (whole-file kinds — null line — first), so the
  // list reads top-to-bottom like the file.
  const ordered = createMemo(() =>
    [...props.fixes()].sort(
      (a, b) => (a.line ?? -1) - (b.line ?? -1) || a.kind.localeCompare(b.kind),
    ),
  );
  // Split safe (bulk-applicable) from risky (opt-in) — rendered as two
  // labelled groups; the risky group carries a warning + is unticked by
  // default (the parent seeds `selected` with safe keys only).
  const safeOrdered = createMemo(() =>
    ordered().filter((f) => f.risk !== "risky"),
  );
  const riskyOrdered = createMemo(() =>
    ordered().filter((f) => f.risk === "risky"),
  );

  const selectedFixes = createMemo(() =>
    ordered().filter((f) => props.selected().has(fixKey(f))),
  );

  // The safe list is windowed the way FindingsView windows findings, and for
  // the same reason transferred (#435): a real delivery carries hundreds of
  // fixes, and every card mounts a full aligned GROUP diff block, so the
  // scroll cap bounds the page while the DOM still grows by one card per fix.
  // The risky group stays a plain <For> below the window: small, opt-in, and
  // its warning framing reads better whole.
  let scrollEl!: HTMLDivElement;
  const virtualizer = createVirtualizer({
    get count() {
      return safeOrdered().length;
    },
    getScrollElement: () => scrollEl,
    // A seed only — measureElement corrects each mounted card (height varies
    // with the diff block).
    estimateSize: () => 150,
    overscan: 12,
  });

  // Same load-bearing triggers as FindingsView's measure effect — see its
  // comment for the full why: the by-index measurement cache goes stale when
  // the model remaps indices (apply/recompute), the aligned toggle re-renders
  // every card WITHOUT a model change, and the rAF re-measure catches the
  // pre-layout first run.
  createEffect(() => {
    safeOrdered();
    props.aligned?.();
    virtualizer.measure();
    requestAnimationFrame(() => {
      virtualizer.measure();
    });
  });

  // One fix card (checkbox + label + rule link + per-edit diff). Shared by
  // the safe + risky groups.
  const fixCard = (f: Fix): JSX.Element => {
    const key = fixKey(f);
    const byteLevel = f.edits.length === 0;
    return (
      <div class="rounded-lg border border-line bg-surface px-3 py-2 text-sm">
        <label class="flex cursor-pointer items-start gap-2">
          {/* Native in-label input, not the Checkbox primitive: this row's
              label is rich JSX (label text + rule chip + severity badge),
              which the primitive's string `label` cannot express — growing
              its API for one call site would be the speculative kind of
              generality. The in-label input keeps the free toggle-on-click
              and AT behaviour the primitive exists to give. */}
          <input
            type="checkbox"
            class="mt-1"
            checked={props.selected().has(key)}
            onChange={() => {
              props.onToggle(key);
            }}
          />
          <span class="min-w-0 flex-1">
            <span class="text-fg">{f.label}</span>
            <a href={`#${ruleAnchor(f.rule)}`} class="ml-2">
              <Chip tone="neutral" variant="outline" class="hover:text-fg">
                {shortRule(f.rule)}
              </Chip>
            </a>
            <Show when={f.line != null}>
              <span class="ml-2 text-xs text-fg-faint">line {f.line}</span>
            </Show>
            <Show when={props.severityOf}>
              {(severityOf) => (
                <Chip class="ml-1.5" {...chipFor(severityOf()(f))}>
                  {severityOf()(f) ?? "unlabelled"}
                </Chip>
              )}
            </Show>
          </span>
        </label>
        <Show
          when={!byteLevel}
          fallback={
            <p class="mt-1 pl-6 text-xs text-fg-faint italic">
              Whole-file change (no per-line diff).
            </p>
          }
        >
          <pre class="mono mt-2 max-w-full overflow-x-auto rounded-sm bg-surface-code p-2 text-xs leading-relaxed text-fg-soft">
            <For each={f.edits}>
              {(edit) =>
                props.aligned?.() ? (
                  <FixBlockDiff edit={edit} lines={lines} />
                ) : (
                  <EditDiff edit={edit} lines={lines} />
                )
              }
            </For>
          </pre>
        </Show>
      </div>
    );
  };

  return (
    <Show
      when={props.fixes().length > 0}
      fallback={
        <div class="rounded-lg border border-line bg-surface p-6 text-sm text-fg-muted">
          No automatic fixes available for this file.
        </div>
      }
    >
      <div class="flex min-w-0 flex-col gap-3">
        <div class="flex flex-wrap items-center gap-3">
          <ArmedButton
            variant="primary"
            confirm={`Apply ${selectedFixes().length} selected fix${selectedFixes().length === 1 ? "" : "es"}?`}
            disabled={selectedFixes().length === 0}
            onConfirm={() => {
              props.onApply(selectedFixes());
            }}
          >
            Apply selected ({selectedFixes().length})
          </ArmedButton>
          <span class="text-xs text-fg-faint">
            {props.fixes().length} fix{props.fixes().length === 1 ? "" : "es"}{" "}
            available
          </span>
        </div>

        {/* scroll-region (#407): a dirty file can carry hundreds of fixes —
            the cards scroll inside the cap while the Apply bar above stays
            put, rather than growing the page by one card per fix. Card
            spacing lives on each virtual row (pb-3), not a flex gap: the
            rows are absolutely positioned, so a gap would never separate
            them. shrink-0 on the sizing div is load-bearing — its only
            children are absolutely positioned, so its min-content height is
            zero and the flex column would otherwise crush it flat instead
            of letting it overflow into the scroll. */}
        <div ref={scrollEl} class="scroll-region flex min-w-0 flex-col">
          <div
            class="relative w-full shrink-0"
            style={{ height: `${virtualizer.getTotalSize()}px` }}
          >
            <For each={virtualizer.getVirtualItems()}>
              {(vi) => {
                // Reactive row read + index guard, as in FindingsView: an
                // apply shrinks safeOrdered() under still-mounted indices,
                // and a once-captured fix would render stale content.
                const fix = () => safeOrdered()[vi.index];
                return (
                  <Show when={fix()}>
                    {(f) => (
                      <div
                        data-index={vi.index}
                        ref={(el) => {
                          queueMicrotask(() => {
                            virtualizer.measureElement(el);
                          });
                        }}
                        class="pb-3"
                        style={{
                          position: "absolute",
                          top: 0,
                          left: 0,
                          width: "100%",
                          transform: `translateY(${vi.start}px)`,
                        }}
                      >
                        {fixCard(f())}
                      </div>
                    )}
                  </Show>
                );
              }}
            </For>
          </div>

          <Show when={riskyOrdered().length > 0}>
            <div class="rounded-lg border border-warn/45 bg-warn-quiet px-3 py-2">
              <p class="text-sm font-medium text-warn">
                Risky fixes ({riskyOrdered().length}) — opt-in
              </p>
              <p class="mt-0.5 text-xs text-fg-dim">
                These guess intent (a lossy or surprising rewrite) and are{" "}
                <span class="font-medium">excluded from "Fix all safe"</span>.
                Review and tick the ones you want, then Apply selected.
              </p>
              <div class="mt-2 flex flex-col gap-2">
                <For each={riskyOrdered()}>{(f) => fixCard(f)}</For>
              </div>
            </div>
          </Show>
        </div>
      </div>
    </Show>
  );
};
