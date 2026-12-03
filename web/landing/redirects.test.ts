import { describe, expect, it } from "vitest";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

// laterite.dev/beta/ was a hand-built page of this build until the beta
// announcement became the blog's first post (#1240). The URL was shared, so it
// answers with a permanent redirect from public/_redirects, which the Worker's
// static-assets layer reads (the file itself is never served).
//
// Nothing else ties the redirect to the post. The blog builds the post's URL
// from its front matter (Material's default `{date}/{slug}`), so a changed slug
// or date would leave this file pointing at a 404 on another host, with every
// build green. This reads both and holds them together. The preview server
// does not apply `_redirects`, so the e2e suite cannot see it either.

const REDIRECTS = resolve(import.meta.dirname, "public/_redirects");
const POST = resolve(
  import.meta.dirname,
  "../blog/docs/posts/2026-11-25-laterite-is-in-beta.md",
);

function postUrl(markdown: string): string {
  const front = /^---\n([\s\S]*?)\n---\n/.exec(markdown)?.[1] ?? "";
  const date = /^date:\s*(\d{4})-(\d{2})-(\d{2})\s*$/m.exec(front);
  const slug = /^slug:\s*(\S+)\s*$/m.exec(front)?.[1];
  if (!date || !slug) throw new Error("the beta post has no date or slug");
  return `https://blog.laterite.dev/${date[1]}/${date[2]}/${date[3]}/${slug}/`;
}

const rules = readFileSync(REDIRECTS, "utf8")
  .split("\n")
  .filter((line) => line.trim() !== "")
  .map((line) => line.trim().split(/\s+/));

describe("the /beta/ redirect", () => {
  it("is a permanent redirect from both spellings to the blog post", () => {
    const target = postUrl(readFileSync(POST, "utf8"));
    for (const source of ["/beta/", "/beta"]) {
      expect(rules, `no rule for ${source}`).toContainEqual([
        source,
        target,
        "301",
      ]);
    }
  });

  // Cloudflare ignores a malformed line rather than failing the deploy, so a
  // typo here would surface only as a live 404.
  it("has only well-formed lines", () => {
    // Matched as one string so a failure prints the offending line whole.
    for (const rule of rules) {
      expect(rule.join(" ")).toMatch(/^\/\S* \S+ (301|302|303|307|308)$/);
    }
  });
});
