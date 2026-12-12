# Post 4: LinkedIn

![The code in this post, drawn as an image](code.png)

![Errors left after each cleaning step](steps.png)

![Errors in the file as sent, by rule](by_rule.png)

---

I validated a real AGS file from a public archive. 1,488 errors.

It is not as bad as it looks. The findings come back as a table, so you can count them:

```python
import laterite

ags = laterite.read("your_file.ags")
report = ags.validate().report
report.findings.group_by("rule").len()
```

1,394 of the 1,488 are one thing: line endings.

```python
fixed = ags.fix()
```

66 left: it also rewrote the dates to match their declared unit and dropped three repeated rows. The rest are decisions, such as which side of a date mismatch is wrong and which of two definitions to keep. One more call to `fix()` and five small edits by hand, and the file validates clean, with not one borehole, stratum or sample value changed.

All six steps, and the decision in each: [link]

Contains British Geological Survey materials ©NERC 2026.

#AGS4 #geotechnics #python #dataquality
