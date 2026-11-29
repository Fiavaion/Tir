Start a new tutorial series for Tír with the tutorial-series skill. This is a first pass only: Steps 0 to 2b. Stop at APPROVAL 1 with the proposed video list. Once I approve it, write the shot lists and pass the 2b read-aloud review and lint. Don't narrate or film yet.

Tír is my offline, node-based terrain generator, a Rust/egui desktop app, in D:\MarkTO\AIprojects\Tir. Treat that repo as read-only, as the skill says. Read D:\MarkTO\AIprojects\Tir\docs\tuts\CAPTURE.md first. It was written for you and covers:
- the version to pin: v0.1.0 = commit b022642;
- the modes and main areas, the Recipes and the Scenes to use as demo data;
- the TIR_HOME sandbox and the start-up variables;
- the buttons a take must never press;
- the two ways the interface could be driven.

For the survey, also read docs\guide\*.md and docs\RELEASE-NOTES-0.1.0.md there. They name features the way users see them.

Before any shot lists:
1. Tuts has no kind for an egui app yet. Bring me a proposed Decision before writing it: either the desktop kind through UI Automation (Tír has accesskit on), or a new egui kind built like imgui/QUADmapper, with a Tír-side film hook built on its off-screen window driver (CAPTURE.md recommends the hook). If we go with the hook, write its contract the way projects\quadmapper\film-hook-prompt.md does, and send it to Tír as fix request T-001.
2. Confirm the name's pronunciation with me before adding any pronounce entry. Tír is said "Teer". Don't touch voice.json.
3. Audit the interface at the capture size. If you need pictures of Tír's screens, ask the Tír session for them in a fix request. Don't run anything inside the Tír repo.

Fix loop with Tír. When filming or the survey finds a Tír bug, or something Tír lacks for capture, don't work around it and don't write me a paste-in prompt. Send it to the Tír session as D:\MarkTO\AIprojects\Tir\docs\tuts\FIX-REQUESTS.md describes:
- Find the session with ListAgents: the one whose name starts with "tir-". Send with SendMessage. Load both with ToolSearch if they are deferred.
- One request per message. Number them T-001, T-002 and so on. Use the format in that file, including its "Procedure:" line, and keep your own record in projects\tir\fix-requests.md.
- If there is no tir- session, or more than one, tell me instead of guessing.
- While a request is open, carry on with the videos it doesn't touch. Don't poll or chase.
- When "Tír fix T-… done at <hash>" comes back, record it, update the commit pin, and redo only the screens the reply says changed.
- "needs the owner" means wait for me. "declined" means record the reason and ask me if it blocks a video.
- Before filming, later, send "Tír pin request: main" and pin the hash the gate reply gives.

At the end of the first pass, tell me:
- the video list (or the shot lists, once approved);
- the kind Decision;
- the fix requests sent and their state;
- what's needed before Step 3.
