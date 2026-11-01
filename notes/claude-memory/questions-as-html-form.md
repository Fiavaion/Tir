---
name: questions-as-html-form
description: Owner wants questions delivered as a local HTML form with fields, an Export button, and speech-to-text on every text field
metadata:
  type: feedback
---

When there are questions for the owner, write a local HTML file (fields, options, Export to JSON) and open it, instead of asking them in chat. Every text field gets a mic button (Web Speech API) for dictation.

**Why:** owner request, 30 Oct 2026; they prefer answering in a form and speaking rather than typing.
**How to apply:** for Tír, put forms in `docs/build/questions/<date>-<topic>.html`, open them with `open`, and read the exported JSON from ~/Downloads when they say it's done. Template: `docs/build/questions/2026-10-30-decisions.html`.
