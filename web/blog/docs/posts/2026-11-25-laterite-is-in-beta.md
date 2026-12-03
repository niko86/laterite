---
date: 2026-11-25
slug: laterite-is-in-beta
categories:
  - Announcement
description: >-
  laterite, an open-source toolkit for the AGS4 geotechnical data format, is in
  public beta: one Rust engine behind Python, Node, DuckDB, the browser and the
  command line.
---

# laterite is in beta

After many months of work I'm finally comfortable posting about laterite, my
open-source toolkit for the AGS4 data format. It's available now as a public
beta.

<!-- more -->

I started laterite as a pet project to see if I could make AGS4 parsing faster.
It was also a way to learn how to use AI on something bigger than a script or
small helper library. For most AGS4 files speed isn't a problem, and
python-ags4 feels instant on small ones. That changes on major land and
offshore infrastructure projects, where the files are already large, and AGS4
4.2 added 26 new groups, some of them very data-heavy. The CPT groups are the
obvious example, with `CPTT` holding cone readings every 10 to 20 mm over tens
of metres of push and many tests to a site.
[AGS-L](https://www.ags.org.uk/data-format/ags4-data-format/ags-l/), the coming
AGS extension for advanced laboratory testing, will add more.

My second reason was more personal. While I like pandas I much prefer polars,
and while Python is great it isn't the right tool for every job, especially
where performance matters. That is why a lot of newer Python libraries are
written in Rust with a thin Python layer on top, using PyO3, which gives you
Rust's speed with Python's ease of use. I built laterite the same way.

When you read a file with laterite you get polars frames back with proper
types, so a `2DP` heading is a float and a `DT` heading is a datetime. Once the
Rust core existed it wasn't much more work to offer it in other places too. So
there are five ways to use it, all in beta:

- Python: `pip install laterite`
- Node: `npm i laterite`
- Browser (WebAssembly): `npm i @laterite/ags4-wasm`
- DuckDB: `INSTALL laterite_ags4 FROM community`
- Command line: the `lat` binary

The DuckDB extension turned out to be more useful than I expected. If you want
to use a language model with AGS data, SQL is what it knows best. It writes SQL
better than pandas or polars code, and much better than code for a library it
has never seen. With laterite an AGS4 file loads straight into DuckDB, so the
model can just write SQL. In DuckDB itself that is
`read_ags('site.ags', 'LOCA')`. In Python and Node it is `.sql("SELECT ...")`
on a file you have read, with every group available as a table.

## How it compares with python-ags4

The python-ags4 library is the AGS Data Format Working Group's own, and it is
what I checked laterite against. I wrote every rule from the published AGS4
specification, not from anyone else's code, and then ran python-ags4's own test
suite against my implementation.

If you only want the speed, change one import so that `python_ags4` becomes
`laterite.compat`, and your existing code runs four to five times faster. Using
laterite's own read is about eleven times faster. The benchmark generates its
own test files, so you can run it yourself. The
[migration page](https://docs.laterite.dev/cookbook/compat/) shows how.

You can check the compatibility yourself too. The python-ags4 1.2.0 test suite
passes 121 of its 131 tests when run against `laterite.compat`. I know why each
of the other ten fails.

Five fail because laterite doesn't pretend to be python-ags4:

```python
from laterite import compat
compat.PYTHON_AGS4_COMPAT   # "1.2.0"
compat.__version__          # "…+compat.python-ags4.1.2.0"
```

I could have reported `"1.2.0"` and passed them, but then anything checking the
version would think it was talking to python-ags4.

Two fail because laterite raises an exception where python-ags4 returns the
error in a dict.

Three are real differences in how a bad file is handled. Where python-ags4
validates an AGS3 file or a non-CSV file, laterite refuses them. And laterite
reports an embedded carriage return under Rule 6, where python-ags4 reports
other rules.

I plan to keep `laterite.compat` up to date with future python-ags4 releases.

Two separate implementations of the same specification are never going to agree
on everything. I've recorded 61 differences so far, and 27 of them change what
you see. They're all on the
[divergences page](https://docs.laterite.dev/reference/divergences/).

## It's a beta

Before 1.0, a minor version might break your code, so please read the changelog
before upgrading. The API will change. The
[support page](https://docs.laterite.dev/reference/support/) explains the rules.

I think the library is in good shape, but it is new and there will be problems.
Please install it, point it at a delivery you already have and see what
happens. If it works, great, and I hope you keep using it. What I most want to
hear about is where it doesn't work, or where it disagrees with python-ags4 in a
way I haven't documented. Tell me on GitHub
[Discussions](https://github.com/niko86/laterite/discussions), or raise an
[Issue](https://github.com/niko86/laterite/issues) if you already know what the
problem is. Please don't send me your data. I don't need it and I'd rather you
didn't. I try to read everything weekly and reply. Fixes will come in regular
releases, as my spare time allows. There's more on the
[feedback page](https://docs.laterite.dev/feedback/).

[See it catch faults](https://laterite.dev/#file){ .md-button .md-button--primary }
[Pick your stack](https://laterite.dev/#install){ .md-button }
