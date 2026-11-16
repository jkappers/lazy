# Verification record

Outcomes of checking the Phase 1 MVP and, in the last section, Phase 2 slice 2A, recorded as **measured** (a number from a defined run), **observed** (seen working, not benchmarked), **failed** (found broken, with what happened), or **unverified** (not checked; do not assume it works). Taken on 2026-10-28 on Linux (Hyprland/Wayland, one 5120×2160 output at 1.25× scale), Rust 1.99.0, PostgreSQL 18.6, GPUI at Zed revision `e5bdd01c`.

## Measured

| Check | Result |
| --- | --- |
| `cargo test --workspace` | 525 passed, 0 failed, 1 ignored (the real-keyring test, run separately) across 42 suites |
| `cargo fmt --all --check`, `cargo clippy --workspace --all-targets` | no differences, no warnings |
| Messaging end-to-end suite (`crates/lazy-e2e/tests/messaging.rs`, 8 tests) repeated | 30 of 30 runs passed |
| GUI end-to-end test (`crates/lazy-e2e/tests/gui.rs`) repeated | 10 of 10 runs passed, no leaked databases |
| Server ordering stress (`lazy-server/tests/realtime.rs`) | 400 messages from concurrent senders with 4 concurrent registrations and a continuously running pruner while 32 subscribers connected mid-stream: every committed event delivered exactly once, in order. The author confirmed the test fails when the subscribe-before-replay rule is removed |
| Client simulation (`lazy-client-core/tests/simulation.rs`) | 60,000 random interleavings of events, history pages, acknowledgments, reconnects, and crash points between cache writes: no duplicate rows, sorted by position, every operation settled once, commit order equals submission order, no message lost across a restart |
| Mounted rows in a 10,000-message timeline | fewer than 150 rows mounted, the newest included (`lazy-ui/tests/app_flow.rs`) |
| Position restore after older history loads | the watched message moved by at most 1 px when 50 older messages were prepended (it moved 78 px before the fix) |
| Shared-crate boundary (`scripts/check-core-deps.sh`) | `lazy-domain`, `lazy-protocol`, and `lazy-client-core` depend on no GPUI, Tokio, HTTP, SQL, or keyring crate |
| Authorization matrix (`lazy-domain/tests/authz_matrix.rs`) | all 32 combinations of role, membership, visibility, and archived state match `AUTHORIZATION.md` |
| Text contrast (`lazy-ui` theme tests) | every text role meets WCAG AA (4.5:1) on its surface in both themes |

## Observed

- **The real UI, rendered.** `cargo run -p lazy-ui --example screens` renders the real views offscreen with GPUI's headless wgpu renderer (the same renderer and text system the app uses, on the real GPU, with no window and nothing on any display) and writes PNGs. Looked at: sign-in (light, dark, with a validation error); the chat view at 1100×720, 820×600, and the 640×480 minimum, in light and dark; an empty channel; pending, in-doubt, and rejected messages; the reconnecting banner with content kept on screen; a multi-line composer; emoji and non-Latin scripts.
- **Two GUI clients through a real server.** In `gui.rs`, two clients, each a real `RootView` with the real runtime pump (`lazy_desktop::start_model`) behind it, register using only the keyboard (Tab to "Create an account", Enter, type, Tab, Enter), exchange a single-line and a two-line message, and end with the same two confirmed messages in the same order with the right authors. The final window images show both clients correctly.
- **Real clients against a real server (headless stacks).** A restarted client resumes its session and shows cached history immediately, with the network down, then resumes from its saved cursor without refetching the newest page. After the server prunes its log, the restarted client gets `cursor_expired` and falls back to a fresh start.
- **Lost acknowledgment.** A proxy lets the server commit a message and swallows the response. The client marks it in doubt, asks the server, and ends with one confirmed message on both clients and one row in the database.
- **Client killed mid-send.** The message commits, the client stops before hearing back, and after restart the journal brings it back in doubt and the server settles it. One message.
- **Dropped connection.** A client loses its connection, the other client sends three messages, and after reconnect the first has all of them once, in order.
- **Sent while unreachable.** The message stays in the timeline, nothing reaches the server, and after the server returns it is delivered exactly once with no action from the sender.
- **Rapid sends keep their order.** 130 back-to-back sends from one client commit in the order sent, and paging back through 133 messages while new ones arrive yields every message exactly once, in order.
- **Server process crash.** The real `lazy-server` binary is SIGKILLed right after acknowledging a message and restarted: the message, its position, and its operation record are intact.
- **Real keyring.** A secret round-tripped through this machine's Secret Service (GNOME Keyring).
- **UI interactions on GPUI's test platform.** Real clicks (located through labelled elements) on Send, Send again for a rejected message (which resubmits as a new operation), the hover Copy button (clipboard receives the text), and Sign out; keyboard-only operation (Tab to Send and Enter; Shift+Tab to a sidebar channel and Enter switches to it); Shift+Enter inserts a newline; a confirmed message updates its row instead of adding one; scrolling to the top requests the page before the oldest loaded message.
- **Desktop app starts.** `lazy-desktop` opened its window (title `Lazy`, 1100×720) and ran for about a minute with no warnings or errors in its log. Its window was not examined further (see the incident below).

## Failed, and fixed

- **Rapid sends committed out of order.** The client launched every send as a separate concurrent request. Fixed with a per-conversation send queue.
- **Paging gap after a snapshot refresh.** A message you sent could be acknowledged below the newest page, and paging from that row skipped messages. Fixed; regression test added.
- **Cache could lose a message after restart.** The client simulation found a case where a restored position ran ahead of the cached messages. Fixed; the cursor and messages are now persisted together in one atomic write.
- **Send button pushed out of the window at the 640 px minimum.** The composer's hint text overflowed and clipped Send. Fixed; the hint now truncates and Send stays fixed. The sidebar also narrows and the rail hides below 760 px.
- **No semibold weight.** The system's default font lacks the weights the design asks for, so names and titles rendered regular. Fixed by bundling IBM Plex Sans (SIL Open Font License; license included).
- **Older history did not load if a flick skipped the threshold.** The scroll handler's range trails the layout by one event and a flick covers about 18 rows, so a 5-row threshold could be skipped entirely. Fixed by prefetching at 30 rows.
- **The reader's place jumped 78 px when older history loaded.** The old first row loses its day separator and author header once it has a predecessor, so it shrinks. Fixed by restoring the watched row's position after the new layout is measured.
- **The sign-in form's "Create an account" link was mouse-only.** The form's buttons are now tab stops operable with Enter or Space; so are the sidebar channels, Sign out, Send, and a failed message's retry button.
- **A too-short username said "Enter your username."** It now explains the rule.
- **Test harness bugs** (not product bugs): a client was only pumped while a test waited on it; the fault-injection proxy ended every connection after the first sever; a stale element label in a test.

## Incident

While trying to see the running app, I took one screenshot of a screen region computed from the window's reported geometry. The image showed other windows on the desktop, not Lazy. I deleted it immediately and took no further captures or desktop input. The real window's appearance on the desktop was therefore not observed; the offscreen renderer above is how the UI was examined instead. Native checks must capture only the app's own window; never use region capture for that.

## Unverified

- **The real window on a real compositor**: how it is presented, window decorations, behavior when moved between displays, fractional scaling (this monitor is at 1.25×), sleep/wake, long-session stability, cold start. The offscreen renders use the same renderer but not a compositor.
- **Real input methods.** Composition, candidate-window placement, and Enter-during-composition on a real IME. Enter-during-composition is proven only on GPUI's test platform with a fixed-width font. Plan task 6.2 covers this.
- **Screen readers.** The text input exposes role, label, and value; caret and selection are not exposed. Nothing was run against a real screen reader. The timeline is not yet accessibility-labelled.
- **Hover and keyboard focus appearance on a real display.** Focus rings are specified and the focus order is tested, but the focus styling was not looked at in a render.
- **macOS and Windows**, and Linux X11. Secure storage on those platforms is untested.
- **CI.** `.github/workflows/ci.yml` and `deny.toml` have never run; `cargo-deny` is not installed here.
- **Performance targets** other than bounded mounted rows (input-to-frame p95 under 16 ms, acknowledgment p95 under 300 ms): not measured.
- **TLS.** The client is built with rustls but has only been exercised over plain HTTP on loopback.
- **Behavior under load** and multi-device use.
- **Mobile builds** of the shared crates (iOS and Android targets are not installed here).

## Known gaps in the MVP

- Only `#general` exists; there is no UI to create channels, direct messages, threads, reactions, search, attachments, or notifications.
- Timeline text cannot be selected; each message has a hover **Copy** button instead, which is mouse-only.
- Some emoji render as small monochrome glyphs (for example ❤️, ☕, and family sequences such as 👩‍👩‍👧‍👦) because GPUI's font fallback picks a text font for them; most emoji, skin tones, and flags render in color. To be revisited with the Phase 2 emoji work.
- No caret blink in the composer. Double-click-drag selects by character, not word.
- Event-log retention defaults to 30 days and keeps the newest 1,000 events; receipts are kept indefinitely.
- Registration is open to anyone who can reach the server; the first registrant becomes the workspace owner. There is no rate limiting.

## Phase 2, slice 2A: conversations and read state

**Measured.** `cargo test --workspace`: 518 passed, 0 failed. Server: 98 tests (79 integration, 19 unit), including a stress test with 400 messages, concurrent senders, a running pruner, and membership churn while 32 subscribers are connected; the author confirmed a deliberate leak mutation fails the stress test and 5 of 7 delivery tests. Client: 80 new core scenarios, 3 new transport tests, and a simulation extended with read state that passed 150,000 cases (two injected bugs confirmed its checks bite). UI: 147 tests. Conversation end-to-end suite (`crates/lazy-e2e/tests/conversations.rs`, 5 tests) passed 30 of 30 runs; the older messaging suite 15 of 15 and the GUI test 5 of 5 after the contract change. The unread-count query on a 100,000-message conversation: 4 buffers, 0.04 ms (the first version scanned all 100,000 rows).

**Observed, with real clients against the real server and Postgres:**
- Creating a public channel, browsing it from another account, joining, chatting, leaving (member counts update for the other side); a new account belongs to the default channel only; nobody can leave or archive the default channel.
- A private channel is invisible in browsing until the creator adds someone; the person added sees it appear and its earlier history.
- **Removal while offline.** A member's network drops, they are removed and the channel keeps talking, and on reconnect they learn they were removed, are told so, and never see what followed. After a restart nothing about the channel returns from their local cache. (The server's own tests check the same at the protocol level: no message events reach a removed subscriber on replay.)
- Direct conversations: opening the same one twice, or both people opening it at the same instant, yields exactly one; titles read naturally for each side; adding a person opens a different group with no history while the original stays intact; a person added to the group never sees the earlier direct conversation.
- Read state across two devices of one account: unread counts accumulate on both, reading on one clears both, the person's own messages never count as unread, messages that arrive while they watch the bottom never pile up, and a favorite set on one device appears on the other.
- Archiving keeps history readable, a send into an archived channel is refused with a visible failed row, unarchiving reopens it, and a taken channel name is refused with an explanation.
- Offscreen renders of the new UI (sidebar with Favorites, Channels, Direct messages, unread and mention badges, "New messages" divider, header actions, every dialog, the archived and empty-workspace states, and the create-channel dialog at the 640×480 minimum) were looked at and corrected.

**Failed, and fixed (found by the forks' tests):** the details dialog's "Add people" never opened because the dialog dropped its own subscription on close; word selection could split a grapheme cluster and undo/redo could restore a caret mid-cluster (both found by a property test that then passed 12 of 12 repeats); a stale mark-read answer can leave the unread count briefly off until the next state event corrects it (documented, not a defect in the rules).

**Failed after the slice, and fixed (reported from real use):**
- **Text typed into any input was unreadable when the system theme changed after the window opened** (dark brown text on a dark brown box). Every text input took its colors from the theme once, at creation, while everything around it re-read the theme on each render, so a window that opened believing the system was light and then learned it was dark kept light-theme text on dark-theme boxes. Reproduced offscreen (`screens` scene 23), fixed by deriving an input's style from the live theme on every render, and covered by four regression tests that fail when the fix is disabled.
- **An existing profile showed "the content cache was unreadable".** A cache saved before this slice could not be parsed by the new code and was reported as corruption. The cache now records its protocol version; one from an older version is discarded silently, damage is still reported, a newer one is left untouched. Three tests.
- **A running server lost its database** when I stopped the shared dev Postgres at the end of a verification run. Tests now use a separate instance (`scripts/test.sh`, port 54330); the dev instance is never stopped or reset by test runs.

**Unverified:**
- The new dialogs and menus have no screen-reader labels, and their focus rings and hover states have not been looked at on a real display.
- Real IME in the new dialogs' text fields.
- Switching the system between light and dark while the app runs, on a real compositor: the fix is verified by installing the other theme in a headless window, not by an actual system change.
- Window-activation reporting: the test window never reports itself active, so only the initial report is proven.
- "Add people" to a channel lists everyone in the workspace, because the client has no member list for a channel yet.
- The server and client rules for what leave and remove return are accepted as any success status; the contract does not pin them.

## Phase 2, slice 2B: message lifecycle and rich text

**Measured.** `scripts/test.sh` (whole workspace, test Postgres): 719 passed, 0 failed, 2 ignored (the long markdown soak and a real-keyring test). Fmt, clippy (all targets), `scripts/check-core-deps.sh`, and rustdoc with warnings denied are clean.
- *Markdown.* The source syntax and its inverse have property tests (never panics, always a valid document or a limit error, source written from a parsed document parses back to it) and pathological-input tests that finish in linear time. A soak of 100 runs of 400,000 markup-dense random inputs (40 million) found no round-trip failure after the last fix; earlier runs found rare cases one at a time (word-boundary escapes, link marks, marker runs merging at a span change, span nesting), each fixed and pinned by an example test. One arrangement found along the way has no source that parses back exactly; it keeps its words and loses only its formatting, and a test pins that.
- *Server.* 21 lifecycle tests (edit, stale, idempotent retry after later edits, op-id misuse, no-op, authorization, archived, deletion, tombstones in replay, races between edit and delete); repeated 10 times at 16 threads. Four mutations (including removing the message row lock) were each caught by 4 to 6 tests. The migration was run on a populated database in the previous schema, and a version-1 message was then served, edited, and deleted.
- *Client.* 64 new core scenarios, 6 new transport tests (12 repeats, no failures), and the simulation extended with edits, deletes, tombstone replay, restarts, and snapshots; it passed 300,000 cases in release mode and found 9 real defects (a deleted message resurrected by an in-flight history page, a journal release before its write, the live-counted unread set lost across restart, and others), all fixed. Nine behaviors were broken one at a time; all nine were caught.
- *UI.* 27 new interaction tests with real key events (roving cursor, actions menu, edit, delete dialog, shortcuts, conflict display) and 32 offscreen screens read in light and dark (rich messages, nesting, wide code wrapping, editing states, delete dialog, narrow width). Defects found and fixed from the screens: code ligatures (`->`, `>=`), a faint dark quote bar, a focus ring through the toolbar, an unreadable error prefix.
- *End to end* (`crates/lazy-e2e/tests/lifecycle.rs`, 6 tests, real clients and server): formatted messages arrive as structured documents and the editor offers back the same source; an edit reaches the author, a reader, and a latecomer, keeps its place, keeps the old revision on the server, and a no-op edit commits nothing; a stale edit keeps the person's text, shows the newer version, and can replace it; a deleted message leaves every screen, drops the unread count, and no copy of either of its texts remains in messages, revisions, or the event log; the owner removes another person's message; edits and a deletion made while a client was away arrive by replay from the cached cursor with no history download; a permalink opens a message beyond the first page and a link into a private channel reveals nothing.

**Failed, and fixed (while building):** a test fallback pointed at the dev Postgres when `DATABASE_URL` was unset (two files); both now use the test instance.

**Unverified:**
- Screen reader: message rows have no roles and the caret and selection are not exposed. Real IME for the editor and the formatting shortcuts (only simulated composition was tested). Real hover, clipboard, glyph metrics, and scaling.
- The permalink bound (10 pages) is tested in the core, not against a conversation of thousands of messages.
- Deleting a message that a thread depends on (slice 2D), and the migration's index rebuild on a very large `messages` table (it blocks writes while it runs).
- The version-1 to version-2 document upgrade was tested with stored version-1 documents on the server and in caches; a very old client talking to a version-3 server is refused by the protocol version check, not exercised.

## Phase 2, slice 2C-1: emoji and reactions

**Measured.** `scripts/test.sh` (whole workspace, test Postgres): 875 passed, 0 failed, 2 ignored. Fmt, clippy (all targets), `scripts/check-core-deps.sh`, and rustdoc with warnings denied are clean.
- *Domain.* 14 tests for the dataset (search ranking, shortcode completion, skin tones, variation-selector normalization, shortcode replacement that leaves `10:30:45`, escaped, and code text alone, the reaction value on the wire).
- *Server.* 19 new reaction tests (idempotence with no event and no position bump, ordering, the 50-kind limit, canonical form, authorization and archived channels, replay for a returning subscriber, a removed member receiving nothing, deletion, four concurrency tests that check each state change is exactly one event with no gaps); repeated 10 times at 16 threads. Mutations (idempotency check, kind limit, message-row lock, ordering, delete cleanup) each fail 2 to 10 tests. The 0005 migration ran against a populated 0004 database and the real server then served it. A page of 100 messages gets its reactions in one query, about 0.1 ms on 300,000 messages and 90,000 reactions.
- *Client.* 31 new core scenarios, 6 transport tests, and the simulation extended with several people reacting, lost answers, in-flight pages, snapshots, restarts, replay, deletes, and edits; it passed 200,000 cases in release mode (644,523 reaction events delivered, 66,632 restarts from caches). It asserts that every surviving row ends with the server's reactions and version, that no row's version ever goes backwards, and that no cache write is ahead of a change its cursor passed. Eleven behaviors were broken one at a time and all were caught; the simulation alone catches the six involving in-flight pages and versions.
- *UI.* 26 emoji interaction tests with real key events (picker navigation in 2D, search, skin tone, recents, focus and Escape, IME-composition guard, chips, menu, autocomplete), 2 rendering tests that shape 14 emoji kinds through GPUI's real text system with only Lazy's fonts loaded, 5 focus-origin tests. All 1,923 emoji were rendered and none was a broken glyph. Screens (`.dev/screens-2c1`) were read in light and dark. The picker opened in about 31 ms (debug build, test platform).
- *End to end* (`crates/lazy-e2e/tests/reactions.rs`, 6 tests): reactions from several people reach everyone in first-use order, a latecomer reads them from history, withdrawing the last removes the emoji; a reaction made while a client was away arrives by replay from its cached cursor with no history download; the 50-kind limit is refused with a notice and room can be made; deleting a message removes its reactions and a racing late reaction cannot bring it back; shortcodes in a sent message become emoji except in code, and the editor offers the emoji back; emoji preferences survive a restart and a damaged file reads as defaults without a complaint. The real-window test (`gui.rs`) now also sets a reaction through the keyboard-driven picker in one window and sees the coloured chip in the other, and edits and deletes through the real views.

**Failed, and fixed (found by the end-to-end tests):** after saving an edit begun with Up in the composer, keyboard focus stayed on the timeline row instead of returning to the composer; fixed and covered by five focus-origin tests.

**Unverified:**
- Tooltips (drawn standalone, never exercised by a real hover), real IME, a screen reader, real pointer and clipboard behavior, and display scaling.
- Autocomplete floats at the composer's left edge, not at the caret. Clicking the emoji button while the picker is open closes and reopens it.
- A release build of the picker (the one release run failed to build); executable size grew by about 10.7 MB for the emoji font.
- Emoji in channel topics and display names still use the system font fallback.

## Phase 2, slice 2C-2: mentions and user groups

**Measured.** `scripts/test.sh` (whole workspace, test Postgres): 1,034 passed, 0 failed, 3 ignored (the two long markdown soaks and a real-keyring test). Fmt, clippy (all targets), `scripts/check-core-deps.sh`, and rustdoc with warnings denied are clean. The end-to-end crate was run 8 times in a row with no failure after two races in my own new tests were fixed (below).
- *Domain.* Mentions are part of the markdown syntax. 17 new tests (a mention opens only at a word start and never inside an address, the longest known name wins, `@alice.` and `_@alice_` end correctly, escapes and code keep a literal `@`, round trips through source, version-3 documents only when a mention is present, limits, linear time on 40,000 bytes of `@`) and a soak of 16 million mention-heavy random inputs with no round-trip failure; the earlier soak was re-run (30 runs) with no failure.
- *Server.* 30 new tests across mentions (16) and groups (14) plus the 0005-to-0006 upgrade test on a populated database; 169 server tests in all, repeated 10 times at 16 threads. 24 mutations were each caught (two survived at first and led to new tests, one of them a rename racing a registration). The namespace race tests hold the handle's advisory lock themselves, start the competing operation, assert it stays blocked, then commit the conflicting row. The real binary was run with `migrate`, then `serve --no-migrate --no-seed`, on a populated 0005 database. On 1.2 million messages (a 1-million-message channel of 5,000 members) every mention count was an index-only scan: 0.08 ms caught up, 0.75 ms for 2,000 `@channel` messages, 6.7 ms for a person with 22,000 mentions, about 5 ms for all 101 conversations of one person. Those timings are from a debug build with other work running.
- *Client.* 37 new core scenarios; the simulation extended with mentions, edits that add or remove the person, deletes, and member lists, 200,000 release cases (426,000 mentioning messages, 122,000 edits that change who is mentioned, 110,000 deletions of mentioning messages, 62,000 restarts from a cache), and 15 mutations all caught (three only after new tests). The simulation found four real defects, all fixed: a stale member-list answer accepted after the lists were dropped, a mark-read answer ahead of a deletion event subtracting twice, a baseline-counted message subtracted again on deletion, and reading past an untracked baseline mention leaving the mention count above the unread count.
- *UI.* 33 new interaction tests with real key events (autocomplete for each kind, not in code, not during composition, Enter still sends when closed; rendering with marks, tint and the unknown-target fallback; the groups dialog's create, edit, delete, validation, errors, permissions, and focus), screens in light and dark read and corrected (empty groups list, faint notes on the tinted row in dark mode, primary buttons with no keyboard focus ring, a dialog body that could push Save off a short window).
- *End to end* (`crates/lazy-e2e/tests/mentions.rs`, 7 tests, and one real-window test): a mention counts for the person named and not for others until they read; `@channel` reaches everyone, is a flag with no per-person rows, and is not offered to a member in the default channel (typing it there mentions no one); editing a person out and back in, and deleting the message, correct the mention count; an admin creates a group that arrives for everyone, naming it notifies only its members, changing its membership applies to later messages only, and deleting it leaves earlier messages as they were; a member cannot create a group, a group cannot take a person's handle or a reserved word, and a new account cannot register a group's handle or a reserved word; autocomplete offers only people who can see the conversation (members only in a private channel, workspace members marked as outside a public one) and typing a non-member's name stays text; a mention made while a client was away arrives by replay from the cached cursor. In the real-window test Alice types `@bo`, accepts the suggestion with the keyboard, and Bob's window shows a pill reading his display name on a tinted row.

**Failed, and fixed (found by the end-to-end tests):** two races in the new tests themselves. A name was typed before the client had fetched, or been told of, the channel's member list, so it stayed plain text as designed; the tests now wait for the member list to contain the person. The product consequence is real and unaddressed: a person who types a mention in the instant after switching channels can lose it silently (see Unverified).

**Unverified:**
- A mention typed within about a hundred milliseconds of switching channels, before the member list arrives, stays plain text with no warning. Holding a send that contains `@` until the list arrives is planned.
- The real input method and screen reader for the autocomplete, the tint's contrast on a real display, popup placement under real text shaping, and a pill wrapping across a line.
- Server timings on a release build and with a cold cache. A durable database that applied a draft of migration 0006 would reject the final one (the file was edited in place before any such database existed here).
- The migration of a very large production-sized `events` table (an `UPDATE` over the whole log in 0004, and new indexes since).

## Phase 2, slice 2D: threads

**Measured.** `scripts/test.sh --no-fail-fast` (whole workspace, test Postgres): 1,217 passed, 0 failed, 3 ignored, and no build errors. Fmt, clippy (all targets), `scripts/check-core-deps.sh`, and rustdoc with warnings denied are clean.
- *Server.* 23 new thread tests (summary fields, repliers order and cap, `as_of`, idempotent replies, invalid roots, deleted-root rules, tombstone roots appearing in and leaving history, in-channel listing, channel and thread counts, mark-read clamping, follow rules including an explicit unfollow that sticks, replay for a subscriber that was away, removal during disconnection, archived channels, concurrency with many repliers, replies racing a root deletion and the last reply's deletion), the 0006-to-0007 upgrade on a populated database, and 35 mutations each caught (four led to new tests: the root-row locks and the thread counts in the commands); the race suites repeated 10 times at 16 threads. Measured on 1.48 million messages (280,000 replies in 50,000 threads, debug build, warm cache): 0.2 ms for a channel page, 0.09 ms for a replies page, 1.4 ms for the counts of 2,000 unread replies, 3.2 ms for the thread list of a person following 800 threads, about 21 ms for 20,000, and 95 to 116 ms for the whole bootstrap of that person.
- *Client.* 101 new core scenarios, 7 new transport tests; the simulation extended with threads (replies by several people, in-channel replies, deleted replies and roots including tombstone roots, follows, lost answers, restarts, snapshots, in-flight pages, replay), 200,000 release cases (580,000 replies delivered, 660,000 thread changes, 256,000 thread-state events, 177,000 threads opened). 33 mutations, 30 caught; the others are guards that events cannot reach or code removed afterwards. It found seven real defects, all fixed: a pending follow's placeholder leaking into the cache and counting replies, an in-flight page undoing a deletion or a cleared summary, a root sent by the person never taking the summary the server returned, a deleted root with no placeholder when its creation was never seen, a reply of unknown outcome in a vanished thread that could never be retried or dismissed, a lost fetch of the pane's root leaving it empty for good, and a plain message typed behind a held `@` message overtaking it. It also found that the core was moving the channel's read position for the person's own also-in-channel reply.
- *UI.* 28 interaction tests with real key events (summary lines, the unread dot, the also-in-channel header, a tombstone root, every way into the pane, focus return, the channel's scroll position unchanged with the pane open, closed, and in the narrow replace mode, resizing by keyboard and by drag, tab order, replying with autocomplete, acting on replies, loading older replies while keeping the reader's place) and 20 screens in light and dark, read and corrected (heavy resize handle, full-width summary focus ring, the checkbox's focus ring, a delete dialog with no reply preview, a hint that truncated its useful part, and a jump when older replies load).
- *End to end* (`crates/lazy-e2e/tests/threads.rs`, 7 tests, and one real-window test): replies form a thread that stays out of the channel unless also sent there, with the summary, repliers, and one message shared by the pane and the channel; only what the channel lists counts as unread in the channel; a thread has its own follow and read state (the root's author follows, reading clears it, unfollowing sticks); deleting replies and roots leaves a tombstone only while replies remain and nobody can reply to it; a reply made while a client was away arrives by replay from the cached cursor; a private thread is gone for someone who is removed and the pane closes; a permalink to a reply opens its thread. In the real-window test Bob opens the thread from the actions menu with the keyboard and replies from the pane; Alice's window shows the summary under her message and she opens the pane from the keyboard.

**Failed, and fixed (found while verifying):** my own repeat-run loop treated a build error as a pass; it now counts passing suites and build errors. A reactions end-to-end test fails about one run in four because the client fires a removal and an add in the same instant and the add can reach the server first and be refused at the limit; the client will hold such an add until the removal returns (next slice).

**Unverified:**
- Real input methods and screen readers in the thread pane; a real pointer drag across a compositor, including leaving the window mid-drag; very long threads (hundreds of replies); rows whose height changes while off screen; `ThreadAtBottom` with real window activity (simulated).
- Migration 0007 on a large populated database (it adds checks that scan `messages` and rebuilds two indexes without `CONCURRENTLY`, so it holds locks while it runs); cold-cache timings; more than one server process.
- A follower whose state is purged when a tombstoned root's last reply goes is told nothing, so a client that holds that state keeps it until the next bootstrap (harmless: only followed threads are counted).

## Phase 2, slice 2E: webhook prototype, selection, restoration, empty states; Phase 2 gate

**Measured.** `scripts/test.sh --no-fail-fast` (whole workspace, test Postgres): 1,380 passed, 0 failed, 3 ignored, no build errors; fmt, clippy (all targets), `scripts/check-core-deps.sh`, and rustdoc with warnings denied clean. The end-to-end crate (44 tests, including the real-window ones) ran 6 times in a row with every suite passing.
- *Server.* 20 webhook tests and a third upgrade test (populated 0007 database); 219 server tests in all; race suites repeated 10 times at 16 threads. 28 mutations, 26 caught (two survive because they change nothing observable). The log-redaction test captures everything logged at trace level for good and failing deliveries and asserts neither the real secret nor a guess appears, and that the redacted form does. Over 10 rounds of 20 deliveries racing a revocation, every acknowledged delivery lands before the bot's `member_removed` event.
- *Client.* 446 core tests (webhooks 22, selection restoration 19, reactions 41), 99 runtime tests (10 repeats), simulation 120,000 release cases (including 87,900 restored selections checked after restart and 10,800 withdraw-and-add swaps on full messages), and 21 mutations all caught. The longer simulation found a 2D defect (a stale thread-root summary after two snapshots), fixed.
- *UI.* 425 tests (73 new): selection (a range over loaded messages including rows scrolled out of view; mouse, word, message, Shift+click, auto-scroll, Ctrl+A/Ctrl+C, Shift+Up/Down; emoji, combining marks, CJK; thread pane; one selection at a time; an IME-composition guard), caret restoration, the bot badge, the Integrations section (every view), and the states audit with the wording and offered action of each; 42 new screens read in light and dark and at minimum size, with eight defects fixed (a long error pushing Retry outside the dialog, a selection colour too close to a mention pill's, a list taller than the window hiding the focused row, views falling below the fold at minimum height, the address field showing the end of the address, doubled error wording, an older-history failure bar covering the oldest message, and the audit findings).
- *End to end:* `webhooks.rs` (an admin makes a webhook and is shown its address once; an outside HTTP client posts as the bot with formatting and emoji and a name stays text; the bot is never offered as a person; nobody can edit its message but an admin can delete it; a retry with the same key posts once; a wrong secret and empty text are refused; deleting revokes it, removes the bot from the channel, and keeps its messages for a newcomer; a member cannot manage webhooks and the client never prints the address) and `restore.rs` (a restarted client reopens the same conversation with both drafts and carets, clamped to grapheme boundaries). The reactions test that raced withdrawals and adds now passed 25 of 25 runs.

**Failed, and fixed:** an end-to-end test of mine had a compile error and my repeat loop counted that as a pass (fixed; the loops now count suites and build errors); a real-window test of mine pressed the wrong number of Down keys after the actions menu gained items.

**Phase 2 gate.** Core semantics (conversations, read state, edits, deletions, formatting, permalinks, reactions, mentions and groups, threads, membership removal, replay) pass end-to-end tests against a real server, and private access is enforced during reconnect: a member removed while offline never sees what followed (2A), and a removed member's thread and pane are gone (2D). What the prototype showed about bot identity, authorization, and rendering is in `DECISIONS.md` D16.

**Unverified (Phase 2 as a whole):** real input methods (all composition behavior was tested through GPUI's input handler only); screen readers (roles and labels are set, nothing was heard; banners have no alert role); right-to-left and bidirectional text selection (the test platform uses fixed-width left-to-right text, so offsets were tested); real pointer drag, hover, clipboard (system and primary), display scaling, and long sessions; the one cosmetic issue where a selected list item highlights its bullet as a separate chip; migrations 0004 to 0008 on a large production-sized database (several rebuild indexes without `CONCURRENTLY`); several server processes (the webhook rate limit is per process); and whether the dev database applied an earlier draft of migration 0006.

## Phase 3, slice 3A: attachments

**Measured.** `scripts/test.sh --no-fail-fast` (whole workspace, test Postgres): 1,587 passed, 0 failed, 3 ignored; fmt, clippy (all targets), `scripts/check-core-deps.sh`, and rustdoc with warnings denied clean; the end-to-end crate repeated 4 more times with no failure.
- *Domain.* The pure rules (name sanitising including path separators and bidirectional overrides, magic-number sniffing, "the bytes beat the declared type", active content such as HTML, SVG, scripts, and stylesheets becoming a download, which types preview) and the empty document (valid on the wire, refused by every way of making one from text).
- *Server.* 24 attachment tests plus a fourth upgrade test (populated 0008 database): upload round trip with hash, dimensions and thumbnail; type decisions (a PNG claiming to be a zip, a zip claiming to be a PNG, HTML and SVG as downloads); name sanitising; the size limits including a lying `Content-Length`; idempotent retry and conflict; undecodable and oversize-pixel images; concurrent identical uploads; per-person pending limits; the authorization matrix for upload and download; claiming files in a send (wrong owner, wrong conversation, already attached, eleven files, a missing id sending nothing); attachment-only messages and replies; edit rules; download headers, 304, and HEAD; deletion making files unreachable at once with the bytes removed by the job; pending expiry and the orphan sweep; crash safety between the file write and the row; 254 server tests in all, race suites repeated 8 times at 16 threads. 32 mutations, 30 caught (the two that survive are redundant guards on the ten-file limit). Measured in a release build on loopback: a 25 MiB upload 22 ms alone and 70 ms each with eight at once; a download 10 to 15 ms; memory 31 MB idle and 71 MB at peak (plain files stream); a 12-megapixel image 100 to 130 ms; the files query for a history page of 300,000 messages 0.06 ms.
- *Client.* 53 new core scenarios, 28 file tests and 49 transport tests, the release simulation extended with attachments (120,000 cases: 339,000 files uploaded, 111,000 messages with files committed, 2,100 restarts with files in the journal; invariants: at most three uploads and four image fetches at once, a journal entry never names a file that is not in the outbox, every sent message carries exactly the files it was sent with, nothing left in the outbox), 26 core and 7 runtime mutations all caught. The simulation found three defects, all fixed: a retry journaled a file whose copy had failed, and two ways a reply to an ended thread left copies in the outbox. The default simulation run now uses a fixed seed (30 runs in a row gave identical counters), because a coverage guard on stale edits had become a flaky test.
- *UI.* 51 new tests (476 in all) with simulated drop, paste, and dialog events against the real core: the attach button, drop and paste, the chip tray (progress, failure, retry, remove, keyboard), pending messages with upload progress, image tiles and file chips, the viewer (Left/Right, download, focus), the actions menu items, the copy format, and every edge state; 21 screens in light, dark, and narrow read and corrected (wrapped chip names, a ten-file tray four rows tall, a viewer picture overflowing its box in the real renderer, a wide picture running off the thread pane, file chips changing height when a download failed). A conversation of 50 pictures of 4000 by 3000 scrolled end to end in a debug build asked for only the visible thumbnails, decoded each once, held 60,000 KiB of pixels against a 192 MiB budget, and scrolled back over decoded pictures at 14 ms a step.
- *End to end* (`crates/lazy-e2e/tests/attachments.rs`, 4 tests, with a real attachments directory): two files (a text file by path and a generated PNG as pasted bytes) are uploaded, sent with a caption, and arrive at another client as the server decided them (type, size, SHA-256, dimensions, thumbnail); a thumbnail loads and a download writes exactly the bytes that were sent and checks them; the bytes are on the server's disk; a message can be only files; a page, a mislabelled picture, and an SVG are all served as downloads whatever their names say; a file over the limit is refused before anything reaches the server; deleting the message makes its file unreachable at once; a thread reply carries files and the channel shows none.

**Unverified.**
- Drag and drop across a real compositor, real clipboard images and file lists (pasting copied files works only where GPUI reads it: Wayland and macOS, not X11), real file dialogs and portals including the suggested file name, "Show in folder", screen readers, high-DPI scaling, and decoding photos of tens of megapixels (only small generated images were decoded in tests).
- Memory under several large image uploads at once (eight 12-megapixel uploads peaked at 462 MB; four at the 64-megapixel cap could reach about 1 GB); EXIF orientation (thumbnails ignore it, so a phone photo can show rotated); behavior with several server processes sharing one directory; power-loss durability; migration 0009 on a very large database and the orphan sweep listing a very large directory.
- A large upload over a real network and the large-body refusal path of a real proxy.

## Phase 3, slice 3B: custom emoji

**Measured.** `scripts/test.sh --no-fail-fast` (whole workspace, test Postgres): 1,736 passed, 0 failed, 4 ignored (the long soaks and a real-keyring test); fmt, clippy (all targets), `scripts/check-core-deps.sh`, and rustdoc with warnings denied clean; the end-to-end crate repeated 5 more times with no failure.
- *Domain.* The name rules (a name that is a standard shortcode is refused; `ab` turned out to be one), the reaction type as an enum (custom emoji name by identity, `custom:{id}` on the wire), the inline `:name:` in markdown (a name opens only at a word start, is not recognized in code or after a backslash, `10:30:45` is untouched, a literal `:name:` is written back escaped so editing never turns text into an emoji), and a soak of 12 million emoji-heavy random inputs with no round-trip failure; the earlier mention and base soaks were re-run with no failure.
- *Server.* 22 tests and an upgrade test from a populated 0009 database: upload round trip (stored PNG decodes, long side at most 128, aspect kept, small images not enlarged, a GIF's first frame, an EXIF-rotated JPEG), name rules and clashes, the authorization matrix, limits (500 live, size, the pixel cap, undecodable), idempotent upload and conflict, headers and 304, soft delete (event, file removed by the job, name freed, existing messages unaffected), rename by identity, use in messages and reactions (live ok; unknown, deleted, or another workspace's refused; an edit keeps an old deleted emoji; withdrawing allowed), concurrency (eight uploads for one name give one winner; ten uploads for the last three places give exactly three; eight renames to one name give one winner; a deletion against uses over 8 rounds never lets a use land after it), and lock tests that hold the emoji row; 277 server tests in all, race suites repeated 8 times at 16 threads. 65 mutations: 63 caught by failing tests, one by a hang, one survives (the media-type filter before the decoder changes nothing observable because the decoder refuses the same types with the same error).
- *Client.* 34 new core scenarios (536 in all), 7 emoji file tests, the release simulation extended with custom emoji in messages and reactions plus rename, delete, and restarts (120,000 cases: 255,000 emoji events, 94,000 renames, 94,000 deletions, 40,700 messages with emoji, 22,900 uses of an emoji that was gone refused), and 20 mutations all caught; the simulation found no core defect (only a retry loop in its own simulated person).
- *UI.* 44 new interaction tests (543 in all) and 33 screens in light, dark, and narrow read and corrected (a tall picture overflowing its picker cell, dialog rows that shrank to fit with Rename and Delete floating mid-row, a delete confirmation running out of the dialog, a sending error shown as a red outline on the wrong field, a truncated preview line, and a title that never changed per view). The tests also caught five real bugs: an unknown emoji read as `:unknown-emoji:` instead of the name its message was written with, a suggestion's picture fetched but never decoded after it arrived, a failed picture causing a wasteful re-layout, leaving a form mid-upload later pulling the person out of whatever view they had moved to, and the name field staying editable during an upload.
- *End to end* (`crates/lazy-e2e/tests/emoji.rs`, 2 tests): only an admin adds an emoji (a member's attempt is refused); a 400 by 200 picture is stored as 128 by 64 and arrives at another client as a small PNG; `:party_parrot:` in a message becomes the emoji (and `:tada:` still the standard one), the editor writes the name back, and another person reacts with it; renaming changes how it reads and disturbs nothing; deleting leaves its name to show, refuses new uses, still lets the reaction be withdrawn, and a new message with the old name stays text; a name already live, a standard shortcode, and a text file named like a picture are all refused, and after deleting, the name is free again.

**Failed, and fixed:** my first end-to-end test was missing a trait import (a compile error, caught at once; the repeat loops now treat build errors as failures).

**Unverified.**
- Animated emoji are not animated (first frame only); the spaces-under-a-painted-picture technique and vertical alignment were checked only with the bundled IBM Plex Sans on a 2x headless renderer, not with real system fonts, other scale factors, or right-to-left text; screen readers (only an aria label and button roles are set); the real file dialog and input method for the add form.
- Only the composer's autocomplete list was looked at in screenshots (the editor's and the thread box's share its renderer and are covered by tests).
- A workspace member removed through an administration API (there is none yet; the server test deletes the membership row); emoji in link text and code (not supported).
- Memory under several 4-megapixel decodes at once alongside attachment thumbnails (four at a time share the same slots).

## Phase 3, slice 3C: search

**Measured.** `scripts/test.sh --no-fail-fast` (whole workspace, test Postgres): 1,913 passed, 0 failed, 5 ignored (the long soaks and a real-keyring test); fmt, clippy (all targets), `scripts/check-core-deps.sh`, and rustdoc with warnings denied clean; the end-to-end crate repeated 5 more times with no failure.
- *Domain.* The query parser (words, phrases, exclusions, the five filters, dates, limits, "a colon that is not a filter is text", any script, and never panicking on hostile input).
- *Server.* 20 search tests plus 5 unit tests and an upgrade test from a populated 0010 database; 303 server tests in all. The access matrix (private channel member and non-member, public channel non-member sees the hit and the conversation, direct conversations, removed members, workspace outsiders, archived channels), every query feature and filter combination, dates at UTC boundaries, `has:image` versus `has:file`, file-name hits, CJK, accents (no folding, documented), emoji, combining marks, highlight ranges in characters, edit reindexing, deleted messages and tombstone roots, replies, `@name` and `:name:` text, relevance ordering, the truncated flag, paging and the offset cap, invalid and hostile queries (quotes, backslashes, `& | ! ( ) < > : *`, NUL, very long words), the timeout answering `unavailable`, and concurrency with sends, edits, and deletes. 40 mutations: 39 caught, one survives (a predicate that changes nothing observable and exists only so the planner uses the partial index). Query plans were reviewed on 1,000,000 messages and fixed where slow (see D19 for the numbers).
- *Client.* 45 new core scenarios (582 in all), 18 new runtime tests, and the release simulation extended with search runs interleaved with edits, deletions, restarts, and snapshots (120,000 cases: 261,526 search requests, 143,552 answers shown, 30,129 answers to requests already superseded) asserting no stale answer is ever shown, no hit for a deleted message survives its deletion, and results are cleared at sign-out; 21 mutations all caught (one only after the test learned to require a hang-up within 2 seconds). The simulation found one defect in the new code: after a snapshot resync a deletion in the gap is never delivered, so the hit stayed on screen; a resync now re-runs the shown search.
- *UI.* 84 new tests (627 in all) with real key events (the debounce with a controllable clock, supersession, chips that edit the text, sort, errors and retry, load more, recents, Ctrl+F from the composer and the timeline, Escape restoring focus, opening hits in channels, threads, and unjoined channels, the tab order proven stop by stop, highlights with emoji, CJK, and combining marks) and 22 screens read and corrected (an author line wrapping above the snippet and overflowing at narrow widths, a meaningless sort control when idle, near-invisible skeleton bars, a sort control showing the wrong order beside a parse error, a results list that had no height, and a Close button in the wrong tab position). A 200-result list paged in in 383 ms in a debug build and moved at about 16 ms a step.
- *End to end* (`crates/lazy-e2e/tests/search.rs`, 3 tests, and one real-window test): a search finds what the person can read and nothing else (public things yes, a private channel never, no hint that it exists; prefix, phrase, exclusion, and filters; a hit in a channel the person has not joined says so and opening it offers to join; edits reindex and deletions remove; being added to and removed from a private channel changes what is found); a long result list pages 20, 40, 60, sorts newest first, and a newcomer opening a hit far back lands on the message; a CJK and emoji message is found with highlight ranges on the matched characters, a file is found by its name and `has:file` narrows to files, and a query that does not parse sends nothing. In the real window, Ctrl+F from the composer, a word, Enter shows highlighted results, and Down then Enter opens the conversation at the message, highlighted.

**Failed, and fixed (found while verifying):** my first far-back test used a client that had been online for every message (so the message was already loaded); it now uses a newcomer. The real-window test raced the view consuming its jump target and now asserts the observable outcome (search closes on the opened conversation).

**Unverified.**
- A real input method in the search field; screen readers; Ctrl+F and Alt+Home and Alt+End on real keyboard layouts and on a Mac; other scale factors and system fonts; a very long snippet at a much narrower width.
- Disk-cold timings (no root to drop caches); the GIN index size and frequency-driven plan choices on a real corpus (the seed vocabulary is 5,000 synthetic words); several large workspaces in one database (newest-first walks would read other workspaces' rows); a real server-side `unavailable` over a long session (no end-to-end test produces one).
- Screens 13 and 20 still show the old timeout wording (not re-rendered), and for a workspace that is gone the core's banner and the results area say the same sentence.

## Phase 3, slice 3D: notifications and attention

**Measured.** `scripts/test.sh --no-fail-fast` (whole workspace, test Postgres): 2,046 passed, 0 failed, 6 ignored (the long soaks and a real-keyring test); fmt, clippy (all targets), `scripts/check-core-deps.sh`, and rustdoc with warnings denied clean; the end-to-end crate repeated 5 more times with no failure.
- *Domain.* The rules as one pure function, tested as a decision table and by a property test over every combination of conversation kind, reply, mention, `@channel`, levels, mute, thread following, and settings (the author is never told; muted and `nothing` silence everything; whatever notifies had an allowed reason); quiet hours in the person's own time, wrapping midnight, by day of the start, validated; the status type (trimmed, 100 characters, no control characters, ends at its time); and the fuzzy matcher for the coming quick switcher (a case-insensitive subsequence match preferring starts of candidates and words and runs, with property tests that positions are strictly increasing and spell the query).
- *Server.* 20 notification tests and an upgrade test from a populated 0011 database (324 server tests in all): settings round trip and validation, idempotence with no event on an identical request, owner-only events (another person never receives them; a second device does) and replay, per-conversation preferences with the read-access matrix and deletion on leaving, defaults deleting the row, status (set, clear, expiry without an event, past expiry refused, custom emoji checks, bots refused, workspace broadcast and replay), the inbox (ordering, cursor paging, unread filter, access, tombstoned and emptied roots, counts), read-all with its cap, and two devices racing; 37 mutations, every one detected (35 by failing tests, one by a hang, one only after a new test that holds the person's lock). Race suites repeated 6 times at 16 threads. The inbox query was redesigned after measuring (see D20).
- *Client.* 47 new core scenarios (630 in all), 5 new runtime tests, and the release simulation extended with settings, preferences, mutes, snoozes, statuses, threads, replays, restarts, and inbox runs (120,000 cases twice: 8,773 notifications sent, 275,788 badges announced, 35,859 inboxes opened); its oracle re-derives, for every message event, from what the core shows, whether a notification is due and requires one exactly then, never twice for one message, with the announced badge always equal to `attention_count()` and the inbox converging to the server's followed threads. 18 mutations all caught. It found one defect in the new code: after a snapshot resync a thread followed during the gap was missing from an open inbox; now fixed and kept as a regression test.
- *UI and desktop.* 26 new tests (653 for UI and desktop) with real events: the bell menu, the Preferences dialog's edits becoming the right core inputs with validation messages, the inbox's navigation and states, the notifier wiring with the fake notifier (the notify, clear, retract, and badge calls and the click path), the title badge including 99+, muted dimming, status rendering, the paused indicator, and the clock feed; 22 screens in light, dark, and narrow read and corrected (inbox rows that clipped their text, level controls twice as tall as needed, keyboard focus landing below the fold in a short window, a dialog saying "Notifications are on." during quiet hours while the 🔕 showed, and scenes that never sent the clock).
- *End to end* (`crates/lazy-e2e/tests/notifications.rs`, 4 tests): live messages notify exactly by the rules (a direct message notifies as Direct with the sender as title and counts as attention and badge; a plain channel message does not and a mention does; muting silences even a mention; a level of all notifies every message; a pause shows nothing but keeps the message and the count; looking at the conversation suppresses it; your own message and the history of a replay never notify, while a new live one does); settings, a mute, and a status follow the person to a second signed-in device and not to anyone else, a status is hidden when it ends by the core's clock and an already-ended one is refused; and the thread inbox lists followed threads newest activity first with the latest reply, reading one thread leaves the other unread, the Unread filter and "mark all read" work.

**Failed, and fixed:** my restart test sent `@bob` before Alice's client had been told Bob was in the channel, so it stayed plain text as designed; the tests now wait for the member list to contain the person. (The product consequence remains known: a mention typed within moments of someone joining can stay text.)

**Unverified.**
- A real notification daemon (replace by id, withdraw, the Open action, grouping), click-to-activate raising the window under Wayland, and the launcher count signal: the notifier is compile-checked and tested with a fake only, and degrades silently with no session bus.
- Real IME in the status and quiet-hours fields; screen readers; the inbox over a long session; a snooze across a real day boundary (quiet hours are covered by domain tests but not by the simulation); the member list in the Details dialog does not show statuses.
- Server timings are from a debug build with a warm cache.

## Phase 3, slice 3E: discovery

**Measured.** `scripts/test.sh --no-fail-fast` (whole workspace, test Postgres): 2,162 passed, 0 failed, 7 ignored (the long soaks, the real-keyring test, and the discovery performance harness); fmt, clippy (all targets), `scripts/check-core-deps.sh`, and rustdoc with warnings denied clean; the end-to-end crate (64 tests) repeated 5 times on the test database with no failure.
- *Server.* 338 server tests (324 before): 13 in `tests/discovery.rs` and an upgrade test from a populated 0012 database. Directory filters, sort, paging, literal `%`, `_`, and `\`, private channels never listed, archived; people paging, search on both name and username, an exactly full page, bots left out of the list but not the profile, another workspace `not_found`; saved set and unset idempotence with exactly one event per real change and none otherwise, a second device receiving it and other people never, list order and cursor paging (including page sizes over 100), deleted and unreadable messages left out and returning, the access matrix, the bootstrap cap, two devices racing the same message. Race suites repeated 6 times at 16 threads. 36 mutations, all detected (34 by failing tests, 2 by hanging); no defect in the server code, but the run exposed four test gaps (every test display name was "User <username>", which hid the username half of the search; no exactly full people page; page sizes over 100; a public channel's reader hearing their own save), now covered. Query plans and timings are in D21: the first page of every list is index-ordered.
- *Client.* 659 core tests (630 before; 29 new in `tests/discovery.rs`, including a 300-case property test of the quick switcher: every result matches, never a conversation the person is not in, archived after live), 90 runtime unit tests (5 new), the upgrade test for the new recents file; the release simulation extended with saves and unsaves here and on another device, the saved list, people, profile, directory (pages of two, answers out of order), and the switcher with restarts through the recents file (120,000 cases twice with random seeds; the default 1,500-case run moved to a new fixed seed, and its rarest counters are now thin: 2 edits committed and 2 notifications clicked, because each slice dilutes the older actions). 20 mutations all caught (two needed new tests, two patterns first missed after formatting). The simulation found one defect in the new code: a message saved on this device while the saved list was open could be missing from the list for good, because the server had answered the list before it processed the save; now fixed (the list is asked for again on the server's word) and kept as a regression test.
- *UI.* 44 new tests (697 for UI and desktop) driving real key and mouse events: the switcher (open, close, recents, matching, a person with no conversation, fixed places, browse-matching, markers, scrolling to the highlighted row), saved (menu, marker, rows, keyboard, jump, remove, paging, states), people and profile (states, the timeline author and menu routes, Details members), and the channel directory (query, filter, sort, paging, tab order, archived). 22 screens in light, dark, and 640x480 read and corrected: the keyboard was lost after "Try again" in five views and while the thread inbox and saved lists loaded (the list's tab stop was not drawn in those states; now the whole body is the stop, with regression tests), the People glyph drew as a colour emoji, wide windows spread names and badges apart (list capped at 760 px), "Archived" showed twice, the saved mark was a tiny red emoji (now a star in the accent colour), the switcher did not scroll to the highlighted row, and the message menu order would have moved existing keyboard sequences.
- *End to end* (`crates/lazy-e2e/tests/discovery.rs`, 5 tests): the directory filters by name and topic, by joined state, and by member count, joining updates the rows, and a private channel is never listed; 53 channels page 50 then 3 with no repeat or gap; the people directory lists, searches on a username fragment, opens a profile with the role and join date, and shows a status set by that person; the switcher offers a person with no conversation until one exists, opens a direct message, orders recents, and its recents survive a restart; saved messages reach the person's other device and not other people, list newest saved first, removal reaches the open list, the bootstrap restores the markers after a restart, and a message deleted by its author leaves the list.

**Failed, and fixed:** my first quick switcher test asked for a person before the client had been told they joined (as in 3D, the test now waits for the member list), and asserted a wrong list of recents (the place the app opened on is legitimately the oldest recent). I also ran the end-to-end crate five times with plain `cargo test`, which read `crates/lazy-e2e/.env` and so used the dev Postgres (`:54329`) for its scratch databases instead of the test one; no data of the dev database was involved and no scratch database was left, but the file now points at `:54330` so no invocation can do it again. One runtime test, `a_dead_server_is_unknown_not_rejected`, failed once in ten runs while the machine was busy: it picks its "dead" port by binding and dropping a listener, so another process can take the port in between. It is outside this slice and was not changed.

**Unverified.**
- A real IME in the three new search fields (directory, people, quick switcher); screen readers; the Cmd+K binding on a Mac (compiled, never run); the directory list with hundreds of channels (it is a plain scrolling list, not virtualised); the sidebar at 640x480 is crowded now that it has three more rows (it scrolls; the layout was not reworked).
- Directories and saved lists in the hundreds of thousands through the real server and client together; server timings are from a debug build with a warm cache; a text query over people or channels reads every candidate (no `pg_trgm`).
- A message saved earlier than the newest 2,000 shows as not saved in its conversation until the saved list has been paged to it (accepted in D21).

## Phase 3, slice 3F: workspace administration

**Measured.** `scripts/test.sh --no-fail-fast` (whole workspace, test Postgres): 2,290 passed, 0 failed, 7 ignored; fmt, clippy (all targets), `scripts/check-core-deps.sh`, and rustdoc with warnings denied clean; the end-to-end crate (67 tests, including the 5 headless GUI ones) repeated 5 times on the test database with no failure.
- *Domain.* The role-change table checked for every actor, target, new role, and owner count (and as a property: an admin or member never changes an owner; the last owner is never demoted), the deactivation table, the channel-creation policy, settings reading with missing fields, invitation-code shape, workspace names.
- *Server.* 360 server tests (338 before): 21 in `tests/administration.rs` and an upgrade test from a populated 0013 database. The role matrix through the HTTP API against the domain function; the last owner, including two owners demoting each other at once; invitations (validation and limits, listing and states, revoking, `max_uses` of 1 won by exactly one of two simultaneous registrations, each of the four failures answering identically, invite-only registration, `open_registration` off); workspace `PATCH` (validation, no-change means no event, admins only, event to everyone). Deactivation: one test asks 45 requests as a deactivated person and as a stranger and requires equal answers; a connected deactivated person's subscription ends with a `forbidden` frame and cannot resume from the start, an old cursor, or the head; reactivation restores. 37 mutations, all detected (35 on the first run; the two survivors, a subscribe-time check that is redundant unless nothing is left to replay and deactivated owners counting as remaining owners, led to tests). Race suites repeated 6 times at 16 threads. The audit of every access path found two real gaps, closed (D22). No query plans were measured: nothing in this slice needs a new index.
- *Client.* 711 core tests (659 before; 50 in `tests/admin.rs`, 2 simulation regressions), 91 runtime unit tests, 42 file and 68 transport tests; the release simulation extended with role changes, deactivation and reactivation of others and of self, settings, invitations, and registering with codes (120,000 cases twice, 144 s and 142 s; the default 1,500-case run on a new fixed seed). 28 mutations: 27 caught (25 by scenario tests, 2 only by the simulation) and 1 equivalent (dropping the subscription handle without cancelling it already ends the connection). The simulation found four defects in the new code, all fixed with tests: a role that dropped in a bootstrap left the invitations open to a non-manager; after the workspace was lost a notification-settings change waiting for its answer was never settled; an open profile and a directory request in flight kept an old role across a snapshot (and the 3E `stale` flag was set but never read); and the inbox stayed "marking read" for good when its answer arrived after the loss (found by the first 120k run, shrunk to 15 actions, kept as a regression).
- *UI.* 35 new tests (732 for UI and desktop; 26 in `tests/administration.rs`): the sidebar links appearing and disappearing with the person's own role, the settings dialog (disabled Save, validation, progress and refusal, following another admin, closing when demoted), the invitations dialog (list states, create, the code panel, copy, typing undone, revoke with confirmation, closing drops the code), profile administration (only allowed roles offered, nothing offered for an owner to an admin, deactivate confirmation, refusals shown, no self-deactivation), the people view's deactivated toggle and styling, the register form's code, the no-access screen and the shell returning, and a source scan that fails if the invite code is exposed anywhere but its field. 22 screens in light, dark, and narrow read and corrected: the admin footer took five lines in a narrow window (now one "Admin" menu), the "Show deactivated" checkbox sat at the top of the people header, and the no-access text was left-aligned under a centred heading.
- *End to end* (`crates/lazy-e2e/tests/administration.rs`, 3 tests): an owner promotes an admin and the admin's own client and a member's open directory both learn at once; an admin cannot touch an owner or make one, and the last owner cannot demote themself; an admin renames the workspace and sets "admins only" and a member sees both live, is refused when updating settings, and is refused when creating a channel; invite-only registration is refused with no code, a wrong code, and a malformed code (before any request), a one-use invitation admits exactly one person who is a member of the workspace with its default channel, the used-up and revoked codes admit no one, and the list shows `used_up` and `revoked`; a deactivated person's client learns it has no access and receives nothing said afterwards, others see them flagged and no longer offered for a mention, only an owner can list them, and after reactivation a fresh sign-in finds the old and new messages and the member role.

**Failed, and fixed:** my first deactivation test read the timeline of the deactivated person's "selected conversation", which no longer exists (correct behavior; it now reads the channel's timeline); `gui.rs` typed into the wrong field after the register form gained its invitation code (one more Shift+Tab; reported by the client fork, fixed with the UI's order). The people-directory toggle sent before the directory is opened is ignored by design.

**Unverified.**
- A real IME in the workspace-name and invitation-code fields; the mouse selecting the code and the real clipboard under Wayland (the keyboard path and Copy are tested); screen readers on the new dialogs.
- Everything over a long session; a real two-device access-loss round trip beyond the three end-to-end tests; the effect of deactivating someone in the middle of an upload, a thread, or a search (the boundary test covers the requests, not every in-flight state).
- Server timings: none taken for this slice.
- The `Debug` text of `Input::Register` and `Input::SignIn` shows the password and invite code; nothing logs an `Input` today and task 3.8's logging must keep it that way.

## Phase 3, slice 3G: several workspaces, profiles and avatars, appearance

**Measured.** `scripts/test.sh --no-fail-fast` (whole workspace, test Postgres): 2,410 passed, 0 failed, 7 ignored; fmt, clippy (all targets), `scripts/check-core-deps.sh`, and rustdoc with warnings denied clean; the end-to-end crate (71 tests, including the 5 headless GUI ones) repeated 5 times on the test database with no failure.
- *Server.* 395 server tests (360 before): creating a workspace (idempotence, conflict, the limit, switched off, owner and default channel and settings, registration's default workspace unchanged, a second workspace's people invisible to the first), accepting an invitation (the four failures identical, already a member, deactivated forbidden, the `max_uses` race, and against a registration on the same invitation), profile fan-out to every workspace and no other, avatars (PNG, JPEG with orientation, WebP, GIF, oversize, a decompression bomb, garbage bytes, a wrong Content-Type, the fetch authorization matrix for a shared workspace, a stranger, a deactivated person, a bot, and oneself, cache headers, delete, versions), a cross-workspace isolation family (a person in A and B never receives, lists, searches, or fetches anything of C, and an event from A's log never reaches a B-only subscriber), an upgrade test from a populated 0014 database; race suites repeated 6 times at 16 threads. 46 mutations: 43 caught by failing tests, 2 by hangs, 1 survives (a pre-check that the same refusal in the change itself makes unreachable through the API).
- *Client.* 752 core tests (711 before; 40 in `tests/workspaces.rs`), 97 runtime unit tests (+1 ignored), 42 file and 72 transport tests; the existing simulation passes (two 120,000-case release runs, 148 s and 146 s) and a new multi-workspace simulation with three workspaces (1,500 cases debug; two 120,000-case release runs of 54 s each) checks the rail invariants and no leakage. 25 mutations, all caught after tests were added for three survivors. The simulations found three defects, all fixed (see D23).
- *UI.* 29 new tests (761 for UI and desktop; 26 in `tests/workspaces.rs`, run six times with no flake): the rail's layout, badges and dots, switching by click, keyboard and Ctrl+n, the 640x480 layout, both Add-a-workspace flows, display-name and picture flows, theme, motion and startup application, and avatar requests with no layout jump. 21 screens in light, dark, and narrow read and corrected (square avatars because a parent's overflow clip is rectangular; the active bar and ring invisible in dark; the header clipped at 640 px; a "Connecting…" banner on a working chat because it used the worst connection across all workspaces; the badge covering the initials; the Join dialog jumping in height; people known only from the directory never showing a picture). A latent defect since 3D was found and fixed: a click on a Preferences control at the fold was lost because focusing it scrolled the dialog.
- *End to end* (`crates/lazy-e2e/tests/workspaces.rs`, 4 tests): a person creates a second workspace and each keeps to itself (Bob is not in Acme and sees none of its conversations; a direct message in the other workspace shows on the rail and in the total but not in what Acme shows, produces exactly one notification titled with the other workspace's name, and the active workspace keeps its own attention count; switching restores each; a restart opens on the workspace left active); an invitation brings an existing account into another workspace as a member (a malformed code is refused locally, using it again consumes nothing, a one-use code admits no one else, and a third person sees nothing of that workspace); a name change reaches every shared workspace and an uploaded picture moves the version, loads, is refused when it is not a picture, and is removed; appearance is kept across a restart and not shared with another device.

**Failed, and fixed:** nothing failed in my tests this time beyond what the forks fixed before reporting (`member()` first fell back to other workspaces, which my "Bob is not in Acme" assertion caught).

**Unverified.**
- The avatar file dialog, real input methods in the workspace-name, invitation-code, display-name, and quick-switcher fields, and the rail with several real workspaces on a real display; hover tooltips (headless runs have no hover); screen readers (roles and labels are set, never heard); high-DPI scaling; long sessions.
- Avatar decoding against the real runtime and server on a large image set; the memory of many 256 px pictures on screen (bounded by the cache limits, not measured).
- "System" for reduced motion means full motion because GPUI cannot read the operating system's preference.
- Two real devices side by side; behaviour with several server processes.

## Phase 3, slices 3H and 3I: commands, desktop integration, logging

**Measured.** `scripts/test.sh --no-fail-fast` (whole workspace, test Postgres): 2,516 passed, 0 failed, 7 ignored; fmt, clippy (all targets), `scripts/check-core-deps.sh`, and rustdoc with warnings denied clean; the end-to-end crate (72 tests, including the 5 headless GUI ones and the new logging test) repeated 5 times on the test database with no failure.
- *UI and desktop.* 837 tests for UI and desktop (761 before): 36 in `tests/commands.rs` (availability by state, the shortcuts through real key events, none firing during composition or inside a dialog, the menu by keyboard, the shortcuts dialog matching the registry, `>` in the switcher), 5 in `tests/dialog_audit.rs`, 4 in `tests/diagnostics.rs` (including the planted-string scan of the report and the clipboard), 12 more registry unit tests, and in the desktop crate 11 for window state (offscreen, shrunk, huge, not finite, previous versions, damaged files), 7 for log rotation and 1 for the watcher on GPUI's test window. 13 screens in `.dev/screens-3h` read and corrected (the menu changed width between tabs, a "Switch to" row for the workspace already open, a menu taller than a 480 px window).
- *Dialog audit.* Every one of the 16 dialogs plus the palette, command menu, emoji picker, and viewer: focus inside on open, Tab and Shift+Tab cycle, Escape closes and the keyboard returns to the composer, Escape during composition cancels it and does not close, Enter commits the composition and submits nothing. With the fix removed the audit reported 18 defects; with it, none.
- *Client.* 766 core tests (752 before; 7 in `tests/redaction.rs`, 7 in `tests/diagnostics.rs`), 100 runtime unit tests (+1 ignored), 42 file and 73 transport tests (the whole runtime suite 15 times in a row, all green); both simulations passed 120,000 release cases (182 s and 61 s); 29 mutations, all caught. The log-capture test runs a scenario against the runtime's in-process stub with a hand-written `tracing::Subscriber` in a child process (a first version in the shared process made another test flaky). The flaky `a_dead_server_is_unknown_not_rejected` (which picked its "dead" port by binding and dropping a listener) now uses port 1 and skips with a message if something listens there.
- *Server.* 405 server tests (395 before): `log_text.rs` and `log_json.rs` run one broad scenario in each format under a capturing subscriber at TRACE (about 70 secret and content strings checked, no SQLx statement logged), `log_audit.rs` fails on any `tracing` call that uses `Debug`, has an unreviewed field, or logs error text, `log_server.rs` covers startup and a panicking handler; 23 mutations all caught (the one directive only a unit test catches is `axum::rejection=off`); 6 repeat runs of the log and webhook suites passed (the first run's log tests took 113 s and 152 s, not reproduced, suspected contention on the shared test Postgres).
- *End to end* (`crates/lazy-e2e/tests/logging.rs`, 1 test): registering by invitation, a wrong password, a refused code, messages, a file with a distinctive name and contents, a topic and description, a status, a search, a save, a refused request, and a display-name change, with real clients, a real server, and real Postgres in one process and a TRACE capture through the server's real filter and through the desktop's real filter: no password, code, message or file text, file name, topic, status, search text, or display name appears, while the request lines name route patterns. It first failed on the `tungstenite` frame logging above; fixed in both filters.

**Failed, and fixed:** the whole-system log test found the WebSocket frame leak (above); a first version of the client's capture test shared a process with another test and made it flaky (now a child process).

**Unverified.**
- The macOS menu bar was never shown; window size, maximize, and position restoration on a real display; Ctrl+, and Ctrl+/ on non-US keyboard layouts; Option+Up and Down on a Mac; a real input method in any dialog; screen readers.
- The desktop's file logger and rotation in a real session over days; the diagnostics dialog's report scrolls only with the mouse in a narrow window (Copy takes it all); "recent errors" in the report depended on the client fork's recording, which was wired after the UI fork rendered its screen (the final suite covers the core's side).
- A dependency that logs content through the `log` crate or at a level the scenario did not reach, or for traffic the scenario did not send, is not proven absent; request lines are logged when the response is produced, so a slow download logs the time to the first byte.

## Dogfood preparation: packaging, deployment, first-run safety (D25)

**Written under a rule of no local builds or tests** (the owner's machine was overloaded by an agent's parallel test link, so everything below that says "not run" waits for GitHub's workflows or the owner's say-so).

**Checked.**
- *Server hardening* (setup code, seed policy, `healthcheck`): 424 server tests passed in the server agent's own run (53 unit, 371 integration, 3 ignored; fmt and clippy clean; five of six repeat runs of the setup, health, log, auth, and administration suites passed, the first run failing 12 tests on "failed to connect test pool", suspected a busy shared test Postgres, not confirmed), 22 mutations all caught. This was before the no-local-builds rule.
- *Deployment pieces, run by hand once:* the server built offline from exactly the file set the Docker image contains (the trimmed workspace resolved without the GPUI git dependency, 44 s, 12 MB stripped); `deploy/smoke-test.sh` passed against that binary started on a throwaway database (health, the setup-code rules, the owner, invitation-only afterwards, sign-in, and the after-restart check), and `lazy-server healthcheck` answered healthy; the database was dropped and no process was left.
- *Measured (2026-10-30, the `server` workflow, run 41155102683 on `f0a3b57`, passed in 59 s with the image layers cached from the earlier run):* `docker compose config` accepts both `docker-compose.yml` and `deploy/coolify/docker-compose.yaml`; the image builds from the Dockerfile; `docker compose up -d --no-build --wait` brings up Postgres 18 and the server on a fresh volume with both services reporting healthy (so the migrations ran against an empty database and `lazy-server healthcheck` answers inside the container); `deploy/smoke-test.sh` passed against it from outside (health with the protocol version; the first account refused with no code and with a wrong code; the right code, a 32-digit hex string, creates the owner; a second account is refused without an invitation and the setup code does not work as one; signing in again; a WebSocket upgrade without credentials gets a 4xx, not a hang or a 5xx); and after `docker compose restart lazy`, and again after `docker compose down` (volumes kept) and `up`, the owner still signs in with the same password and is still the owner. Linux runner only, plain `http://localhost`.
- *Found by the first run of that workflow (run 41141680896, on `0c5d12e`), fixed in `f0a3b57`:* the stack did not start, `yaml: line 35: mapping values are not allowed in this context`. The setup-code error message in `docker-compose.yml` contained "digits: openssl", and in an unquoted YAML value a colon and a space begin a mapping. It was my edit from the setup-code rule change, and it would have stopped everyone following the README's Quick start. The workflow's validity check now covers `docker-compose.yml` as well as the Coolify file, so this kind of mistake fails in seconds.
- *Found by the first Coolify deploy (the owner's, 2026-10-31), fixed (written, not run):* the build failed with `failed to read dockerfile: open Dockerfile: no such file or directory`. Coolify runs `docker compose --project-directory <the repository root>`, so the Coolify compose file's `context: ../..` (written as relative to the file's own folder) pointed at `/`. It is now `context: .`. The `server` workflow's validity step now resolves the Coolify file with `--project-directory .` and checks that its build context holds the `Dockerfile`, so this fails in seconds in CI. That fix and check have not been run; the Coolify deploy has not yet got past this error.
- *Not covered by that run:* the README's own command, `docker compose up -d --build` (the workflow builds the same Dockerfile with buildx and starts with `--no-build`); attachments surviving a restart (the smoke test uploads none, though the volume is declared the same way as Postgres's); a public `https://` address behind a reverse proxy; pushing to `ghcr.io` (`push` was false); an arm64 image; a live Coolify.
- *Linux packages:* the `.deb` (control file, md5sums, the data and control archives, file modes) and the tarball (including `install.sh` install and uninstall into a temporary prefix) were assembled and inspected here from a stripped local build; the declared dependencies come from the binary's linked and `dlopen`ed libraries (libxcb, libxkbcommon, libxkbcommon-x11, libwayland-client, libwayland-egl, libvulkan, libEGL).
- *UI* (server row, relabelled invitation field, Windows and macOS hooks): 854 UI and desktop tests passed in the UI agent's run, then two small edits (an unused import, a collapsed `if`) after which only the server-row tests (16) were re-run; its report is in `CLIENT.md`/`DEPLOY.md` terms in D25 and its screens are in `.dev/screens-srv`.

**Not run.**
- Docker, beyond what the `server` workflow run measured above (the image build, the compose stack, the smoke test, and the restart check have all passed): pushing to `ghcr.io`, the Coolify compose file on a live Coolify (only its `config` check ran), an arm64 image, and a deployment on anyone's own machine. No machine here can run Docker without sudo, and the owner's user is not in the `docker` group.
- The `release` workflow and everything it builds: the macOS universal build (with `runtime-shaders`), the `.dmg`, ad-hoc signing and the unwritten-secret signing/notarization path, the Windows build (the `winresource` build script, `windows_subsystem`, the GPUI Windows shader step), the Inno Setup installer and zip, and the `ubuntu-22.04` build and the `.deb` install check in the workflow. The client had never been compiled for macOS or Windows before; platform problems in the code are expected from the first run.
- The in-app server selection in the client core and runtime: written after the compile-and-test habit stopped; it is not compiled, tested, or simulated, and the sign-in screen's Server row that depends on it was tested only against the recording sink.
- Desktop notifications on macOS (D46, `lazy-desktop/src/macos.rs`). **Measured**: the offer rules (table and property tests), the core's handling (7 tests), the effects reaching the platform (`DesktopSink` with a fake), the banner and the Preferences row (3 UI tests), the previous-shape and damaged prompt files, the bundle-path check. **Observed** (2026-11-02, by the owner, with `scripts/run-client-bundled.sh` on one Mac, an ad-hoc signed bundle): the feature works end to end; the owner did not itemize which steps (system dialog, toast name and icon, replace by conversation, click to open, dock badge, the denied flow and the System Settings link) were checked one by one. **Unverified**: Developer ID signed and notarized builds, the 7-day re-offer in real time (covered by tests with a fake clock), macOS versions other than this one (the Settings link is the Ventura identifier). Windows has no implementation (logs a warning), so nothing was checked there.

## The Soft Signal brand (D26)

**Written, not compiled, run, or rendered.** The palette, the DM Sans and Nunito fonts, the logo, symbol, and Moss pictures, the copy changes, and the window icon in `lazy-ui` and `lazy-desktop` were written under the no-local-builds rule, by reading only. The first compile may find mistakes; the places the author was least sure of are `brand.rs` (the return type of `logo`, `.role` and `.aria_label` on it, the `include_bytes!` paths), `fonts::heading`, `theme.rs` (`c_alpha` and the new fields), `window.icon` in `main.rs`, the `cx` deref into `brand::moss` and `brand::logo` in the inbox, saved, timeline, shell, root, and dialog views, and the tuple type inference in `timeline.rs`'s empty state.
- *Tests changed or added, not run:* `states.rs` (one unit test), `tests/states.rs` (one assertion and four audit rows), a comment in `tests/app_flow.rs`, two new `theme.rs` tests (the kit's verified pairs hold in both themes, the radii), `brand.rs` tests that every picture decodes at its size and the app icon is 256 by 256, and one string in `crates/lazy-e2e/tests/gui.rs`. Ten new `brand-*` scenes in `examples/screens.rs`. Other tests that assert old copy may remain; a compile and a full run will show them.
- *Assets made by hand, not by a build:* the static fonts (`make-static-fonts.py`, names and flags inspected with fontTools, never loaded by the text engine) and the PNG copies of the kit's artwork (the Moss poses converted from the kit's 512 px WebP).
- *Never seen:* nothing has been rendered with the new theme or fonts. Review the `screens` workflow's artifact first (`gh workflow run screens`, then download the run's `screens` artifact), then the packages' icons on each platform.
- *Known visual risks:* DM Sans widths against the fixed-height rows; dark-theme selection pairs just under 4.5:1; GPUI honors a window icon on X11 only; the macOS and Windows icons come straight from the kit (`lazy-app.icns`, `lazy-app.ico`) and were not opened on those systems.


## A quieter sidebar (D27)

- *Written, not run:* the sidebar change (`sidebar.rs`, `shell.rs`) and the tests rewritten for it: `tests/administration.rs` (who may run the administration commands, the Workspace menu opening the dialogs, the finders and footer at 640x480 and 1500x1600), `tests/custom_emoji.rs`, `tests/groups.rs`, `tests/states.rs` (the dialogs opened through Menu, Workspace), `tests/discovery.rs` (the finders share a row; order by row then column). The old tests of the footer links, the "Admin" menu, and the key hints were replaced, not deleted: each claim is now made about the Menu or the command registry. The two screens scenes `3f-20` and `3f-21` were renamed `...sidebar-narrow-...`.
- *Not checked:* how the quiet links line up with the rows' names (a 32 px indent computed from the row padding), the two finders' width in the narrow 208 px sidebar with DM Sans, and that the name-and-picture row reads as a button. Look at the `screens` artifact (`3f-20`, `3f-21`, and the main window scenes).
- *Unchanged and still manual:* screen reader names for the new row ("Preferences") and the finders ("Search, Ctrl+F").

## Release 0.5.0 (the `release` workflow)

- *Observed (GitHub Actions, 2026-10-29):* the desktop client compiles in the `dist` profile on Ubuntu 22.04, Windows Server 2022, and macOS 15 (both `aarch64` and `x86_64` with `runtime-shaders`), which also means the quiet-sidebar code (D27) and the brand code (D26) compile. The `.deb` installs in the job and `ldd` finds every library. The Windows installer (Inno Setup) and zip, the macOS universal disk image, and `SHA256SUMS` were produced and attached to the release.
- *Observed by inspection:* the downloaded files' contents, types, and checksums (see `RELEASE.md`).
- *Failed, then fixed:* the macOS disk image, twice (the second attempt freed disk space, which was not the cause; the third makes the image at an explicit size).
- *Not run when written:* the test suite after the D26 and D27 changes. It has run since: the `ci` run on `1f99b8f` passed, the sidebar tests rewritten for D27 included. *Still not run:* pushing the image to `ghcr.io`; the macOS app and the Windows installer on real machines. (The Docker image and the `server` workflow have run since; see the D25 section.)

## Updating from inside Lazy (D28)

- *Written; its tests passed in the `ci` run on `1f99b8f` (Linux only), all but the Inno Setup change, which no test reaches:* `lazy-client-core/src/update.rs` (versions, file names, the checksum list, the states, with unit tests), `lazy-client-runtime/src/updates.rs` and `tests/updates.rs` (the 30-minute loop, the silent automatic check, the answered manual check, the checked download, reuse of a whole earlier copy, a damaged file thrown away and fetched again, against an in-process stand-in for the release pages), `lazy-ui/src/updates.rs`, `dialogs/updates.rs`, the root view's bar, the Help command, and `tests/updates.rs` (the bar from found to installed, Later, the dialog, no updater), `lazy-desktop/src/updater.rs` (the kinds of install for each system as pure functions of paths, the command each one runs, a `sh -n` syntax check of the three scripts, the saved choice), and the Inno Setup change (`/LAZYUPDATE=1` starts the new Lazy; `RestartApplications=no`). `tests/dialog_audit.rs` gained the new dialog.
- *Observed (2026-10-29, with `curl`):* GitHub answers `releases/latest/download/SHA256SUMS` with two redirects and a plain-text 200 holding the release's five checksums, and `releases/latest` resolves to v0.5.0. That is the one thing the design relies on from outside, and it works today.
- *Not run, in order of how likely it is to need a fix:* the Inno `[Code]` section and the silent flags (the next `release` run compiles the script, nothing more); the macOS swap script on a real Mac, and whether the Keychain asks again afterwards; `pkexec apt-get install` from a desktop session; the tarball path; a real update from one release to the next on any system (impossible until a release newer than 0.5.0 exists and a build that has the updater is installed); the bar's look and its layout above the shell (a flex column around the screen, drawn only while there is something to say); a check behind a proxy; the 30-minute timer over a long session and across a laptop sleeping.
- *Not checked by anyone:* screen reader behavior of the bar (it is a status region) and the dialog, and the bar at narrow widths with long failure text.

## The first run (D29)

- *Written; the tests in it passed in the `ci` run on `1f99b8f` (Linux only; the client's runtime is tested against a stub server, never a real one):* `lazy-domain` (the code alphabet, `invite_code_from_entropy`, `canonical_invite_code`, `format_invite_code`, with unit tests), `lazy-protocol` (the two routes' types and a wire-shape test), `lazy-server/src/onboarding.rs` and `tests/onboarding.rs` (server info for each policy and the setup state; a preview that names the workspace and uses nothing; a code written any way it is copied; every unusable code the one answer; the setup code; older codes), `lazy-client-core` (`ServerFacts`, `InvitationCheck`, the new inputs and effect, `tests/onboarding.rs`), `lazy-client-runtime` (`probe_facts`, the preview effect, `tests/onboarding.rs` against a stub), `lazy-ui/src/onboarding.rs` with `tests/onboarding.rs` (the whole way from an address to the first conversation, a refused code, an open server, an invitation-only server without a code, an old server, an address that does not answer), the root view's switch between the first-run screens and the sign-in card, Copy message to send (and `tests/administration.rs` moved to the new tab order), the large Moss pictures, and `screens` scenes `first-01` to `first-16`. One existing test changed: the code is now 20 characters, not 32 (`lazy-server/tests/administration.rs`).
- *Measured (the `ci` run on `1f99b8f`, Linux only):* `cargo fmt --all --check`, clippy, and all 124 test binaries of the workspace passed (2,684 tests, none failed, 7 ignored by design), and the shared crates built for iOS and Android. It was the first run to execute the first-run, setup-code, and updater code; it includes `tab_walks_a_screen_of_buttons_and_enter_presses_the_one_it_is_on`, added after a render showed Tab doing nothing on a button.
- *Found by the earlier full `ci` runs, all fixed:* ten tests failed in two runs (`41121851797`, one; `41130102051`, nine), and one run stopped at one unformatted line. In the code: the root view chose between the first-run screens and the sign-in card when the window was built, before `Input::Started` had arrived, so someone coming back with a saved server and no session would have seen the first-run screens (now decided when the first signed-out screen is drawn); the header's title could not shrink, so `Details` left a 640 px window at the smallest size with CI's fonts (now the title shrinks first). In tests: the add-a-workspace test expected the old code form; the sign-out test waited for two secrets, but sign-out makes a fresh state key (since `e038941`, before 0.5.0). In CI: the e2e GUI tests needed a software Vulkan driver; the startup-log test connects with a made-up password, which the local test Postgres accepts (it trusts connections) and CI's did not (inferred, not seen, because the server's panic hook hides the message; the run after the fix passed).
- *Not checked by anyone:* the entrance motion itself (the stills are drawn with reduced motion, so they show each screen arrived), and how any of it looks on a real display or at other scales; whether a layout with a flex column inside the scrolling pane scrolls and centres correctly in a short window; whether the file dialog opens (the picture step) on each system; the keyboard order across the screens; a screen reader; what happens when a real server is slow; and the whole path against a real server and a fresh database.
- *Written later; tested in the same `ci` run:* the owner's two screens (name the workspace, the first invitation and its message; `lazy-ui/src/onboarding.rs`, five tests in `lazy-ui/tests/onboarding.rs`, scenes `first-17` to `first-24`), and the setup-code rule (`lazy-server/src/config.rs`: 20 to 64 letters, digits, `-` and `_`, compared in the app's form; unit tests there, `tests/health.rs` for the refusal at start, `tests/setup.rs` for 20 hexadecimal digits). `tests/health.rs` changed: the cases that were a setup code (16 to 19 characters) are now refused.
- *Observed (the `screens` workflow, run 41120056578 on `bdb1b45`):* the library and the `screens` example compile, and all 24 `first-*` stills were read in the light, dark, and narrow variants: the layout, the copy, the step counts (4 for someone invited, 6 for the owner), the checking, unreachable, refused-code, taken-name, empty-name, and waiting states, the invitation card with its code and expiry, and a title that wraps. The stills do not show whether the screens look right to anyone but the author. The test code was compiled and run by `ci`, not by that workflow.
- *Found by those renders, fixed, and seen fixed:* the stills were caught mid-fade (starting the model re-applies the saved motion, so the scenes now choose reduced motion after it); a wrapped title's lines sat about 1.5 times the text size apart (now a 34 px line height). *Found and fixed, seen only in a render that reached the later screens:* Tab did nothing with a button focused, so the picture, invited, share, and done screens could not be walked by keyboard (the onboarding root had no Tab actions; it has them now, as the sign-in form does).
- *Found by a test run:* the user's run of `lazy-client-runtime` passed 105 tests and failed one, `saved_server`'s, which read a JSON object's keys in order (gpui turns on `serde_json`'s `preserve_order`, so a workspace-wide run lists them in file order). The test now sorts the keys; it passed in the `ci` run on `1f99b8f`.
- *Known not to work:* a server whose setup code is 16 to 19 characters, or has other characters, no longer starts (by design, with a message); nothing else known.

## Release 0.6.0 (the `release` workflow)

- *Measured (2026-10-30, run 41160510585 on `6fb307a`; one run, passed first time):* the version check, then Linux in 2 m 28 s, Windows in 4 m, macOS in 8 m 54 s, and the draft pre-release in 8 s. It is the first Windows and macOS build of the first-run, setup-code, and updater code, and the first run through the Inno Setup `[Code]` section (the installer was produced; whether it behaves is not known). The macOS disk image was made at the first attempt (the explicit-size method from 0.5.0). The Linux job's own check passed: the `.deb` installs on a clean Ubuntu 22.04 and every library resolves.
- *Observed by inspection (the downloaded draft, nothing executed):* six files (the `.deb`, tarball, Windows installer and zip, disk image, `SHA256SUMS`); all five checksums match; the `.deb` control file says version 0.6.0 with the expected dependencies; the tarball holds `lazy`, `install.sh`, `lazy.desktop`, the icons, and the licenses; the zip holds `lazy.exe` and the licenses; the installer is a 32-bit Windows GUI executable (as Inno Setup makes); the disk image is an Apple DMG with its `koly` trailer.
- *Found by reading the run, fixed afterwards (written, not run):* the Windows build warned `unused import: File` in `lazy-client-runtime/src/files.rs` (it is used only on Unix, so it is now written `fs::File` at its one use); the `.deb` description, the tarball's `README.txt`, and the release notes still said to choose the server on the sign-in screen, which the first-run screens replaced (and three docs said the same). Those texts are in the 0.6.0 draft as it was built.
- *Measured and observed, after those fixes (2026-10-31, run 41161781734 on `aff7ae0`; passed, Linux 2 m 18 s, Windows 3 m 28 s, macOS 3 m 52 s, release 11 s):* this is the draft to publish; the first draft was deleted. The run log has no compiler warnings on any platform (the unused `File` import is gone). In the downloaded draft (nothing executed) the six files are present and all five checksums match, the `.deb` description and the tarball's `README.txt` now say the first screen asks for the server's address and an invitation code, the release notes say the same, the zip holds `lazy.exe`, and the installer and disk image are the same kinds of file as before. The draft's target is `aff7ae0`. A second run of the same inputs was started by mistake five seconds after this one and cancelled before it finished; it made no release.
- *Remaining installer checks (updated after the user confirmed Windows client use on 2026-10-31):* the macOS app on a real Mac (Gatekeeper, the Keychain), the Windows installer (SmartScreen, the silent flags, `/LAZYUPDATE=1`), the `.deb` and the tarball outside CI; the updater against a real release (it needs one newer than 0.6.0).


## Real deployment and desktop use (2026-10-31)

**Observed by the user.** The server is running successfully on Coolify. The user is using the Windows client and connecting to that server. This confirms real deployment and Windows client connectivity; it does not establish every installer or onboarding path.

**Next.** Install the macOS client and connect it to the same server. Verify launch, sign-in, credential persistence after restart, and messaging between Windows and macOS. Linux installation outside CI, platform-specific installer/update behavior, and the full owner/invitee walkthrough remain unverified.

## Managing incoming webhooks inside Lazy (D30, 2026-10-31)

Built and checked on the Coolify host with a user-local Rust 1.99.0 toolchain and a user-local sysroot of the GPUI system libraries and Mesa's lavapipe (nothing installed system-wide).

- *Measured:* `scripts/test.sh --no-fail-fast -- --test-threads=12`: 2,707 passed, 0 failed. New: 5 server tests (`webhook_management.rs`: outcomes recorded with no content, one entry per run of rate-limited requests, trimming to 100, the workspace list's visibility and health, a new address), the three new endpoints in the deactivated-versus-stranger boundary test, 7 client-core tests, 10 UI tests (`workspace_integrations.rs`), and the dialog audit. The upgrade tests now run migration 0016 on every earlier release's populated database. `cargo fmt --all --check` passes; `cargo clippy --workspace --all-targets` shows only the warning that was already in `lazy-client-runtime/tests/updates.rs`.
- *Observed:* a first full run at the default 48 test threads had 21 `408 Request Timeout`s in `lazy-server/tests/administration.rs` while registering accounts. The file passes alone, and the whole suite passes at 12 threads. This host is also running the production server on Coolify, so the timeouts were load, not a defect.
- *Observed in offscreen renders* (`.dev/screens/4a-01` to `4a-05`, light, dark, and 560 px wide): the list with health lines, the delivery log, adding with the channel choice, a new address shown once, and the empty state.
- *Not checked by anyone:* the dialog on a real display or a real Windows or macOS window; a screen reader; IME in the name field; a real server answering the new endpoints from an installed client (the Coolify server still runs 0.6.0 and does not have them yet); migration 0016 on the production database.

## The D30 server on Coolify, with clients connected (2026-10-31)

- *Observed by the user:* `chat.lazyto.day` was redeployed from `main` at `b5570dc` (migration 0016) with two 0.6.0 clients connected. The update went well, and the clients disconnected and reconnected without trouble. This was the first real redeploy with clients connected; the graceful shutdown and the clients' reconnect and catch-up had only been tested automatically before.
- *Not checked by anyone:* the Integrations dialog against the real server. It needs a 0.7.0 client.

## Durable jobs and encrypted credentials (D31, 2026-10-31)

- *Measured:* `scripts/test.sh --no-fail-fast -- --test-threads=12` passed 2,725 tests with 0 failures, including 9 new job-queue tests (`tests/jobs.rs`) and 5 new credential tests (`tests/credentials.rs`), plus unit tests in both modules.
  - The job tests cover: deduplication, retryable backoff to failure, definitive and unknown outcomes and manual retry, a concurrency bound of 3, two workers never running a job twice (40 jobs), a dead worker's lease being reclaimed (and settled as unknown on the last attempt), lease renewal across three lease lengths, shutdown draining with put-back, delays, and cleanup.
  - The credential tests cover: a round trip with no plaintext in the row, a ciphertext copied into another row refusing to open, revoke and replace, no key configured, and a rotation with `rewrap_all`, including a key dropped too early.
  - `cargo fmt --all --check` passes; clippy shows only the warning already in `lazy-client-runtime/tests/updates.rs`.
- *Not checked by anyone:* the `worker` and `rewrap-credentials` commands as real processes; a key set in Coolify; behaviour across a real redeploy with jobs in flight (none exist until a connector enqueues them).

## The GitHub connector, server side (D32, 2026-10-31)

- *Measured:* the full suite (`scripts/test.sh --no-fail-fast -- --test-threads=12`) passed 2,738 tests with 0 failures. That includes 6 end-to-end tests in `lazy-server/tests/github.rs` against a stand-in for GitHub's API, plus unit tests for escaping, quotes, signatures, the manifest, and repository and organization names.
  - The end-to-end tests cover:
    - connecting through the manifest flow, with a state that works once;
    - secrets that are never readable in the database or the status;
    - refusals: without a key, for members, and for a second connection;
    - a conversion GitHub refuses;
    - unsigned and wrongly signed deliveries, and unknown apps;
    - installations recorded from signed events;
    - subscriptions: needing an installation, normalizing `https://github.com/Last-Refuge/Lazy`, and the bot joining and leaving;
    - deliveries: a pull request posted once despite a duplicate delivery, with its title's markup and `@mention` kept as text; a push listing its commits; filtered and ignored events; nothing of the payload stored beyond the summary;
    - an admin retry that posted nothing twice;
    - disconnecting (secrets erased, bot gone, deliveries refused) and connecting again.
  - The deactivated-versus-stranger boundary test now includes the GitHub status, setup and subscribe endpoints. `cargo fmt --all --check` passes; clippy shows only the warning already in `lazy-client-runtime/tests/updates.rs`.
- *Not checked by anyone:* any of it against the real GitHub (the manifest page and its fields, the app's name rules, installing, real payloads and signatures), and the app's screens, which don't exist yet (slice 2b).
- *Measured (slice 2b, the app's screens):* the full suite passed 2,747 tests with 0 failures.
  - New: 5 client-core tests (`tests/github.rs`), covering who may manage, the status, a setup address kept out of debug strings, subscriptions checked before asking, and reloads after changes.
  - New: 4 UI tests in `lazy-ui/tests/workspace_integrations.rs`, covering the card and view, Escape back to the list, Connect opening the browser at the setup address and forgetting it, Follow with chosen activity, Retry, and Disconnect behind a confirmation.
  - The dialog audit covers the new panel's file.
- *Observed in offscreen renders* (`.dev/screens/4b-01` to `4b-06`): the card, connect, not installed, installed (subscriptions and deliveries), adding, and unavailable at 560 px. The ✓ on selected activity chips draws as √ in DM Sans; selection also shows by fill.

## The GitHub connector on chat.lazyto.day (0.8.1, 2026-11-01)

- *Failed, then fixed:* the first deploy of the 0.8.0 server restart-looped. The runtime image had no CA certificates, building the GitHub HTTPS client failed, and the fallback panicked (`reqwest` `client.rs:2524`). Reproduced locally by hiding the certificates (`SSL_CERT_FILE`/`SSL_CERT_DIR`): exit 101 before the fix; after it the server stays up, `/healthz` answers 200, and a warning says GitHub is unavailable. The image now installs `ca-certificates` (PR #8). 0.8.0 was never published; 0.8.1 replaced it.
- *Failed, then fixed:* the server's `public_url` was Coolify's generated `http://…sslip.io` address, not the domain: `SERVICE_URL_LAZY` kept it after the domain was set (Coolify 4.5.3). `LAZY_PUBLIC_URL`, set in Coolify, now wins over it (PR #10).
- *Observed by the owner:* with `LAZY_CREDENTIALS_KEY` set and 0.8.1 clients, the whole flow worked against the real GitHub. That covers creating the app for `last-refuge` from the manifest, installing it on all repositories, following a repository into a channel, and events posted by the GitHub bot. The `lazy-notify.yml` Actions stopgap was removed afterwards.
- *Not checked:* a key rotation with `rewrap-credentials` in production; Disconnect and reconnect against the real GitHub; review and comment events; behaviour under a burst of deliveries.

## Rich messages, buttons, and link previews (D40, D41, 2026-11-01)

- *Measured:* the full suite passed 2,813 tests with 0 failures (7 ignored). `cargo fmt --all --check` passes; clippy shows only the warning already in `lazy-client-runtime/tests/updates.rs`; `check-core-deps.sh` passes.
  - New for D40:
    - `lazy-domain` `rich` tests: round trips, finding buttons, blocks from a newer server read as unsupported, and bad content refused.
    - A `slack_compat` test turning Block Kit into rich content, with buttons kept only for apps.
    - `lazy-server/tests/interactions.rs`, run against a stand-in app that checks Slack's signature. It covers:
      - a webhook keeping only link buttons;
      - the interactivity address and who may set it;
      - links, unknown actions, and wrong blocks refused;
      - the `block_actions` payload with the stored value and the press id;
      - a private reply, and a failing app;
      - a private channel the presser cannot read refused;
      - a later answer posted and `delete_original`;
      - `replace_original` editing the message as the bot;
      - turning presses off.
    - A client-core test (`tests/apps.rs`): one press at a time, its reply shown like a command's, and failures in the server's words.
  - New for D41:
    - Unit tests: addresses (private, metadata, mapped, NAT64, and the rest refused), addresses checked before connecting (ports, credentials, `localhost`, decimal and hex IPv4), and page parsing. The domain's link choice is covered through the server's test.
    - `lazy-server/tests/link_previews.rs`, run against a stand-in site on 127.0.0.1. It covers:
      - Open Graph and title extraction, and one fetch per workspace;
      - a private channel's previews refused to a non-member;
      - apps' messages and messages without links;
      - redirects followed;
      - redirects to private and metadata addresses, loops, 404s, oversized pages, and a 20-second page all giving no preview, the slow one within 10 seconds;
      - failures remembered;
      - with the default options, nothing on this machine or the private network reached.
    - A client-core test (`tests/previews.rs`): asked for once per revision, late answers dropped, and failures not asked again.
  - The upgrade tests now expect migrations 1 to 25, and the startup log test version 25 (both failed on the first run until updated).
- *Observed in offscreen renders:*
  - `.dev/screens-4f/4f-01` to `4f-05`: rich messages in light, dark, and at 640 px (the side button wraps under the text), a press waiting ("Approve…", "Running Approve…"), and an app's private reply.
  - `.dev/screens-4e/4e-04`: the app's Buttons section.
  - `.dev/screens-4g/4g-01` to `4g-03`: preview cards.
- *Not checked by anyone:*
  - a real Slack app's handler against Lazy's `block_actions`;
  - previews of real sites, which the tests cannot reach (Miro, GitHub, and sites behind bot protection or consent pages may give nothing);
  - IPv6-only sites;
  - the buttons and cards on a real display, by keyboard (the buttons are not tab stops), or with a screen reader.

## The drop-in MVP: video calls (D42, 2026-11-01)

- *Measured:*
  - The media library (`media/`, its own workspace): every test passes, `cargo fmt` and clippy are clean, and `scripts/check-media-deps.sh` finds no `lazy-*` dependency.
    - Unit tests: join tokens (signed, expired, forged, altered, malformed, short secrets); signaling round trips; frames (scaling, mirroring, the store); the test pattern's rate; the resampler; the mixer (buffering, summing, clipping, dropping old audio); Opus and H.264 round trips (colors survive within 24 levels; a requested keyframe arrives).
    - `rtc-client/tests/room.rs`: a real SFU and two clients in one process over loopback UDP. Each sees the other's video in the other's color, and hears the other's tone (decoded loudly enough to count as speaking). Muting and video off reach the other side (the picture goes), video back on returns it, and leaving ends cleanly and empties the tiles. A forged token is refused, a fourth person is refused from a room of three, and another room is separate. It passed 5 runs in a row after two fixes: the tone source stopped at once (a closure kept only part of its handle), and a decoded frame could reappear after video went off.
  - Lazy:
    - `lazy-server/tests/drop_ins.rs`: a reader gets a token for the conversation's room that names them and expires within 11 minutes; a non-member of a private channel gets `not_found`; without a call server the answer is `unavailable`; bad settings are refused, and the secret is not in `Debug`.
    - `lazy-client-core/tests/drop_ins.rs`: one drop-in at a time, joining another leaves the first, late reports from a left call are ignored, a camera failure turns video off, and a failure is shown until dismissed. Signing out leaves.
    - `lazy-e2e` `two_gui_clients_see_each_other_in_a_drop_in`: the real views, runtimes, server, and an in-process SFU, with test-pattern video. Both reach Live with each other listed, each has the other's frames and its own, Bob's video off reaches Alice, and Bob leaving leaves Alice alone. About 11 seconds, including registering.
    - The full suite (`scripts/test.sh`) passed 2,820 tests with 0 failures (7 ignored); `cargo fmt` and `check-core-deps.sh` pass, and clippy shows only the warning already in `lazy-client-runtime/tests/updates.rs`.
    - Renamed from "huddles" to "drop-ins" (D43, 2026-11-02), then rechecked: `cargo fmt --check` and clippy as above; the full suite again passed 2,820 with 0 failures (7 ignored) at `--test-threads=4`. Two earlier runs at full parallelism had server tests fail with `408 Request Timeout` on registration and `PoolTimedOut` while the machine was busy with other work (password hashing is CPU-bound); those files passed alone and in the slower run, so this was load, not the rename. The e2e drop-in screenshot shows "Drop-in · #general" and the "Leave drop-in" button.
    - **Failed on the first real camera** (0.10.0, Linux, 2026-11-02): pressing Start video said "Camera: The camera could not be opened: Could not get device property CameraFormat: Failed to Fufill". nokhwa's `Closest` request picks the nearest size but then looks up frame rates for the exact size asked for (640x480 in YUYV), so a camera without that exact mode cannot open. Fixed in `rtc-video`: the camera opens in its first decodable format, then Lazy picks from the camera's own list (at least 15 fps, the size nearest 640x480 with larger preferred, uncompressed before MJPEG); unit tests cover HD-only, exact-match, and slow-mode lists. **Unverified on a real camera** until the owner retries with the fix.
    - **Still failed in 0.10.1, same message.** The owner's laptop lists an Intel IPU6 raw sensor feed first (`v4l2-ctl`: Bayer formats, sizes stepwise 2x2 to 8160x8190, no frame intervals, so nokhwa finds no modes and fails inside `Camera::new`), and Lazy only tried the first camera; the Logitech Brio plugged in beside it was never tried. Fixed: every camera is tried in turn, raw sensor feeds (names with "ISYS" or " IPU") last, and the error names the first failure if none opens. Unit test for telling raw feeds from webcams. **Unverified on hardware.** The IPU6 camera itself needs libcamera or PipeWire, which Lazy does not use (a later task).
    - **Device choice (2026-11-02).** A Devices menu in the drop-in stage (tabs for camera, microphone, speakers; "Automatic" plus each listed device, the one in use marked), choices saved per computer in `drop-in-devices.json` and applied to the running call. Checked: `rtc-client` `switching_camera_and_microphone_mid_call_reaches_the_other_side` (a real SFU, the other side sees the new picture and hears the microphone go quiet and come back); `lazy-client-core` `device_choices_are_saved_passed_to_the_call_and_switch_it`; the runtime file's tests (round trip, damaged and foreign files, a bad value costs only itself); `lazy-ui` `the_devices_menu_lists_the_devices_and_switches_the_call` (clicks on the real view); and the `lazy-e2e` GUI test, where Alice picks the second test camera and Bob's window shows her picture change. On this machine (no sound server, no camera) the lists are empty apart from ALSA's null device, which is hidden. The full suite passed 2,825 with 0 failures (7 ignored) at `--test-threads=4`, and the media workspace's tests, fmt and clippy pass. **Unverified:** real cameras, microphones and speakers on any system; PulseAudio device names on a PipeWire desktop; whether macOS lists cameras before camera permission is granted; Windows.
    - Two UI tests failed on the first full run because of the new header button: the keyboard walk (one more stop) and the narrowest window (Details pushed off the edge). Favorite now shows only its star in the compact layout.
  - The server builds from exactly what its image copies (`media/Cargo.toml` and `rtc-proto` added to the Dockerfile and `.dockerignore`), and `rtc-sfu` builds from `media/` alone. Docker itself could not be run here (no permission on the socket). The release `rtc-sfu` binary (12 MB) starts with an empty `RTC_PUBLIC_IP`, answers `/healthz`, and refuses a short secret.
- *Observed:* the end-to-end test's headless screenshot (`.dev/drop-in-shots/gui-alice-drop-in.png`) shows the stage above the conversation: "Drop-in in #general · 2 people", Mute, Stop video, Leave, and two tiles with the test pattern and the names; the header has "Leave drop-in".
- *Not checked by anyone:*
  - a real camera, microphone, or speakers on any system (this machine has none);
  - echo with laptop speakers (there is no echo cancellation: use headphones);
  - the macOS and Windows builds of the camera and audio code (nokhwa, cpal, OpenH264 cross-built for Intel macOS), and the camera and microphone permission prompts;
  - two machines on different networks, NAT, or the SFU on Coolify with a published UDP port;
  - latency, CPU, and bandwidth;
  - more than three people;
  - the drop-in stage with a keyboard or screen reader beyond its labels.

## Notices and drop-ins seen from outside (D44, 2026-11-02)

- *Measured (tests):*
  - `rtc-proto` webhook: a signed report verifies while fresh; forged, altered, malformed, stale, or future reports, short secrets, and a token-style signature over the same bytes are refused.
  - `rtc-client/tests/room.rs` `the_host_is_told_who_is_in_a_room`: a real SFU posts signed reports to a stand-in host as Ada joins, Bo joins, Bo leaves, and Ada leaves (the last one empty), in order.
  - `lazy-server/tests/notices.rs`:
    - Joining the workspace, joining, leaving, adding, removing, renaming, setting and clearing the topic, and archiving are each posted as a notice by whoever did it, with the expected words.
    - Notices are not unread, cannot be edited (403), and are not found by search.
    - A drop-in reported in a direct conversation posts "started a drop-in", which is unread for the other person and sets the conversation's `drop_in`. Heartbeats and older reports change nothing. A second person joining updates the notice in place, with no "edited" mark. An empty report ends it ("started a drop-in, which ended after…"). The other person receives created, live, live, edited, none, edited, in that order. A later report starts a new drop-in.
    - Forged and hour-old reports get 401. A room that isn't a conversation, or people who aren't users, change nothing. Without a call server the route refuses.
    - A drop-in that nobody reports on any more is ended by `end_silent`.
  - The existing server tests were updated for the new notices in #general: positions, event lists, and history counts. That review found a real bug: search with only filters (`from:`, `in:`, dates) returned notices; it now skips them. The log audit caught two error texts in log lines; they now log a fixed code or `.describe()`.
  - `lazy-client-core` `only_a_drop_in_notice_counts_and_notifies`:
    - A join notice neither notifies nor counts as unread, even with channels set to all messages.
    - A drop-in notice in a direct conversation notifies as "ZOE started a drop-in", even with message text hidden, and counts as unread.
    - A notice cannot be edited.
  - `lazy-ui` `notices_are_lines_and_a_live_drop_in_can_be_joined`:
    - Notices are drawn as lines, and the drop-in notice shows its card.
    - The sidebar shows the Live badge, and the header shows its button.
    - Join on the notice joins the call.
    - Once the conversation's drop-in clears, the badge goes.
  - `lazy-e2e` `two_gui_clients_see_each_other_in_a_drop_in`, now with the SFU reporting to the real server:
    - Both clients see #general's drop-in with two people and its notice.
    - After Bob leaves he sees Alice still waiting, from outside the call.
    - After Alice leaves, the drop-in clears and the notice says it ended.
  - Other end-to-end tests that read the whole timeline now skip notices.
  - The full suite (`scripts/test.sh`, `--test-threads=4`) passed 2,834 with 0 failures (7 ignored). The media workspace's tests pass. `cargo fmt --check`, `check-core-deps.sh` and `check-media-deps.sh` pass. Clippy shows only the warning already in `lazy-client-runtime/tests/updates.rs`.
- *Observed:* the end-to-end screenshot of Bob while Alice waits shows:
  - **Live 1** on #general in the sidebar;
  - **Join drop-in · 1** in the header;
  - the two quiet "joined the workspace" lines;
  - the "New messages" divider;
  - "Alice Nguyen started a drop-in", with a card reading "Alice Nguyen is in it" and a **Join** button.
- *Not checked by anyone:*
  - a real desktop notification for a drop-in on Linux, macOS, or Windows;
  - the deployed call server reaching Lazy over HTTPS (`RTC_REPORT_URL` on Coolify; the image now installs CA certificates);
  - how notices read with a screen reader;
  - an older client (0.10.2) against this server: by design it shows each notice's words as a message from its author, and a drop-in notice as "(edited)" after it changes.

## Presence (D45, 2026-11-02)

- *Measured (tests):*
  - `presence.rs` unit tests, on a paused clock:
    - a person is online at once;
    - a second device changes nothing;
    - offline comes only after the grace period;
    - reconnecting within the grace period announces nothing;
    - workspaces are separate.
  - `lazy-server/tests/presence.rs`, over real sockets:
    - after `caught_up` a subscriber gets the list, itself included;
    - another person connecting is announced online, and dropping is announced offline after the grace period;
    - a drop and reconnect within the grace period announces nothing (proved by a later marker arriving first).
  - Existing realtime tests are unaffected: the test socket skips presence frames unless asked.
  - `lazy-client-core/tests/presence.rs`: the list and changes set `is_online`; a dropped connection makes it unknown; a change without a list is ignored.
  - `lazy-ui` `direct_conversations_show_whether_the_other_person_is_online`: no mark while unknown, a green dot when online, a ring when offline.
  - `lazy-e2e` `two_clients_exchange_messages`: two real clients each see the other online.
  - The full suite (`scripts/test.sh`, `--test-threads=4`) passed 2,841 with 0 failures (7 ignored). `cargo fmt --check` passes, and clippy shows only the warning already in `lazy-client-runtime/tests/updates.rs`.
- *Observed:* the offscreen screens (`03`/`04-chat-*-wide`) show a green dot on Bob Okafor's avatar in Direct messages and none on the group. The first, smaller, darker dot was hard to see, so it is now 12 px and a brighter green.
- *Not checked by anyone:*
  - two people on the deployed server;
  - many simultaneous connections;
  - how the dot reads to a screen reader (the row's label does not say online yet).

## Emoji on Windows

- *Observed (2026-11-02, by the owner, 0.12.0 on Windows):* the bell, the paperclip and emoji buttons, and every emoji in the picker drew as nothing.
- *Cause, from the pinned GPUI source:* the bundled Noto Color Emoji's glyphs are PNG bitmaps (CBDT). GPUI's DirectWrite renderer (`gpui_windows/src/direct_write.rs`) counts them as color glyphs but rasterizes only COLR layers, so each one drew blank.
- *Change:* the bundled emoji font is now registered on Linux only (`fonts::BUNDLED_EMOJI`), and Windows draws emoji with its own Segoe UI Emoji, a COLR font, by name (`emoji_font::face`).
- *Measured:* on Linux only: `lazy-ui` emoji unit and shaping tests pass and clippy is clean. Linux behaviour is unchanged.
- *Not checked:*
  - the Windows build itself (it compiles only in the `release` workflow);
  - how emoji look on a real Windows machine;
  - emoji newer than the installed Segoe UI Emoji, which may draw as an empty box;
  - flags, which Segoe UI Emoji draws as two letters.

## The web client (D47)

- *Measured (2026-11-03, on this Linux machine):*
  - `lazy-server/tests/web.rs` (7 tests, real server and test Postgres):
    - signing in on the web sets an `HttpOnly`, `SameSite=Strict`, 30-day cookie with no token in the body;
    - the cookie authenticates reads, while a change needs the `x-lazy-web` header and is refused from another origin;
    - web sign-in is refused without the header or from another origin, and a wrong password gets the ordinary error and no cookie;
    - the cookie is `Secure` behind `X-Forwarded-Proto: https`;
    - signing out revokes the session and clears the cookie;
    - the realtime socket takes the cookie only with this server's `Origin`, and then subscribes and catches up;
    - `/web/` is served with the content security policy, `nosniff`, and `no-cache`, `/` and `/web` redirect there, a path outside the directory is 404, and without a directory nothing is served.
  - `lazy-server` `web.rs` unit tests (5): cookie parsing, origin matching (ports, case, look-alike hosts, `X-Forwarded-Host`), the checks per method, the WebSocket's origin, `Secure`.
  - `lazy-web` unit tests, natively (20):
    - escaping, including attributes;
    - documents to HTML, with links only for `http`, `https`, and `mailto`;
    - rows grouped by author and divided by day, with edit and delete offered only on one's own messages;
    - the sidebar, the header, the sign-in form (registration offered unless the server is closed), and a failed sign-in;
    - search snippets with marked matches;
    - the emoji picker, and the word at the caret for suggestions (UTF-16 positions);
    - stored envelopes (newer and damaged told apart) and a journal entry through one;
    - request failures classified as rejected or unknown, query strings, and times and days.
  - The browser test (`scripts/test-web.sh`, `crates/lazy-web/tests/browser/flow.mjs`): two people in Playwright's Chromium 156 (new headless mode) against a real server built from this tree, on a fresh database in the test Postgres. All 19 steps passed, with no page errors:
    - Ada's message reaches Bob live; Bob's reaction from the picker reaches Ada;
    - a thread reply shows as "1 reply" to Bob; an edit shows as "(edited)"; a deleted message disappears for Bob;
    - Bob opens a direct conversation, and Ada sees it in the sidebar with Bob's online dot;
    - an image and a text file upload, Bob sees the thumbnail load and the file's link;
    - Ada creates `#plans`, and Bob finds and joins it from the directory; Bob changes its topic from the channel menu and Ada sees it;
    - search finds a message and opens it; Ctrl+K jumps to a channel;
    - `@bo` and `:tad` complete to `@bob` and 🎉, and the mention highlights the row for Bob;
    - an unread count and a mention badge appear in the sidebar and clear on reading;
    - a reload stays signed in;
    - signing out returns to the sign-in form with no `lazy.` keys left in `localStorage` and no session cookie;
    - a wrong password shows an error;
    - a too-short username shows the server's refusal, and an account is then created in the browser;
    - the notification offer appears only without permission, and **Turn on** asks the browser;
    - at 390 px wide, the sidebar slides over the conversation.
  - Docker: not built here (no access to Docker). Instead, the same files the image copies were put in a scratch directory, and its steps ran there: the workspace loads with its five crates, and `scripts/build-web.sh` builds the bundle with the image's paths. That run found and fixed two problems:
    - the build script assumed `target/` (it now honours `CARGO_TARGET_DIR`);
    - copying all of `crates/` would have brought a `crates/lazy-ui` holding only fonts, which stops the workspace from loading (cargo refuses a member with no manifest). The fonts are now copied outside it.
  - Size: 3.0 MB of WebAssembly, 0.9 MB compressed (served precompressed).
- *Found and fixed while testing in the browser:*
  - a borrow of the core held across an input (an `if let` keeps its scrutinee's borrow for the whole block), which stopped the page when sending;
  - the file chooser's click re-entering the click listener;
  - duplicate row keys in the thread pane;
  - the layout stopping short of the window (an overlay was a grid row);
  - icons drawn from font symbols that this machine (and some others) does not have, which are now SVG;
  - the core not offering notifications because it was never told the time (the runtime now sends a clock tick, as the desktop's does).
- *Not checked by anyone:*
  - the real Docker build, and a deployment behind HTTPS on Coolify;
  - Firefox, Safari, Edge, and a real phone;
  - a screen reader, keyboard-only use beyond the composer and Ctrl+K, and IME composition;
  - a long session (reconnects after sleep, many hours);
  - large workspaces (hundreds of channels, long histories);
  - notifications actually shown by a desktop browser.

## The account menu and changing a password (D48)

- *Measured (2026-11-03, on this Linux machine):*
  - `lazy-server` `auth.rs` `changing_the_password_needs_the_current_one_and_signs_out_other_devices`:
    - a wrong current password is `invalid_credentials`, a short new one is `invalid_request`, and neither ends anything;
    - the change keeps the session that asked and signs out another;
    - the old password stops signing in and the new one works;
    - no session gets `401`.
  - `lazy-client-core`:
    - `a_new_password_is_checked_before_it_is_sent_and_the_outcome_is_worded`: a missing current password, a short new one, a mismatched confirmation, and an unchanged password are all refused before sending; a wrong current password and success are worded; the input's `Debug` holds none of the passwords;
    - `a_username_written_as_a_mention_or_with_spaces_still_signs_in`.
  - `lazy-ui`:
    - the account menu shows the person and every page, and each entry opens Settings on its page;
    - the list's click, Down, and Up (which wraps) work, and the username is on Profile;
    - the password page checks on the spot, sends once (Enter in a field as well as the button), shows a refusal, and on success empties its fields and says so;
    - the dialog audit walks every Settings page (focus trap, Escape, Tab order);
    - the 20 older tests that opened Preferences by clicking the name now go through the menu and pass;
    - the three keyboard tests now start from the page list.
  - The offscreen screens were read: the account menu (`3i-01`), the password page in light and dark with a refusal (`3i-02`, `3i-03`), and the Profile page with the username (`3g-10`). The selected page was hard to see in dark mode, so it now uses the sidebar's selection colour.
  - The browser test (`scripts/test-web.sh`) passed 21 of 21 steps. The new ones:
    - Ada's name opens a menu with `@ada`, and Profile shows her username;
    - a wrong current password is refused;
    - the change goes through, the fields empty, and Ada's other browser session is signed out;
    - only the new password signs in afterwards.
- *Not checked:* a person changing their password on the deployed server; how a screen reader announces the page list.

## Phone behavior in the web client (D49)

- *Observed (2026-11-03):* the owner used the web client in their phone's browser and it worked well. This was before the changes below; which phone and browser was not recorded.
- *Measured (2026-11-03, this Linux machine, Chromium emulating a 390x844 touchscreen, real server on the test Postgres, under the real content security policy):* `crates/lazy-web/tests/browser/phone.mjs`, run directly, passed all 23 checks:
  - no sideways overflow;
  - a tap shows a message's actions, under its text and inside the list, with 40px buttons and no shift in the text; another tap moves or hides them;
  - a reaction can be added by touch, with the picker on screen;
  - with a shorter window, the composer stays on screen, the header at the top, and the list at its newest message; the thread's composer also stays on screen;
  - emulated safe-area insets reach the header and composer;
  - the thread and the sidebar fit the screen;
  - on a desktop-sized window, hover still shows the actions, a click picks nothing, and buttons stay under 40px.
  - The screenshots were read. They showed the actions covering text, then Chromium's tap highlight, and both were fixed.
  - `cargo test -p lazy-web`, `cargo clippy -p lazy-web` for both targets, and `cargo fmt --all --check` passed.
- *Not checked:*
  - a real phone with these changes: a real keyboard (a shorter window stands in for one), a real notch, and iOS Safari, including its page scrolling and zoom on focus;
  - `scripts/test-web.sh` as a whole, including `flow.mjs` with these changes and running `phone.mjs` after it;
  - VoiceOver and TalkBack: a tap on a message may not be reachable with a screen reader;
  - a native shell of any kind, which is not built.

## The phone apps (D49)

- *Measured (2026-11-04, this Linux machine):*
  - The Android debug APK builds (2.5 MB; `./gradlew assembleDebug`).
  - On an Android 14 test-image emulator without hardware acceleration, through real taps: first run asks for the server, a bad address is refused, and a good one loads the web view below the status bar.
  - On Android 14 and 15 test-image emulators without acceleration, the web view's process traps (SIGTRAP) on every page, including plain HTML with no script, so nothing past loading could run here. The app's crash handling was seen working: after repeated crashes it stopped and showed the no-connection screen.
  - That trap was narrowed down on Android 15, with a plain page. It is a deliberate abort on the renderer's main thread, at the same address across runs. Turning the JIT off, the hang monitor off, or some allocator and V8 features off did not stop it, nor did `-gpu guest` or one CPU core. With the GPU off or in single-process mode, the debug port could not be reached and a crash report still appeared. The cause was not found; the symbols to read it are not available here. Whether hardware acceleration stops it is not yet known. (It did not appear in the accelerated run below, which also used another machine and system image, so that is not a controlled comparison and the cause is still unknown.)
  - `phone.mjs` in Chromium with the shell's user agent: back closes a menu, the sidebar, a thread, and a picture in turn and answers false with nothing open; a picture opens over the page and loads; Change server is offered only in a shell; a popover stays open and moves up when only the height changes, and closes when the width does.
  - `cargo test -p lazy-web`, `cargo clippy -p lazy-web` for both targets, and `cargo fmt --all --check` passed.
  - The Swift files pass a syntax check with the Linux toolchain (`swiftc -frontend -parse`), and the iOS plist, project file, and icon catalog parse. A syntax check finds no type errors or wrong iOS calls.
  - XcodeGen, built on Linux, generates the Xcode project from `project.yml`: both Swift files and the icon catalog are in the app target, the scheme has the app and its UI test target, and the bundle id and minimum iOS version are as written. It was not opened in Xcode.
  - `scripts/android.sh test` ran whole on this machine with `LAZY_ANDROID_NO_KVM=1`: setup, build, the throwaway server and its own Postgres, the emulator, install, and the native steps of the test. It stopped at the web view's crash, with a non-zero exit, and left no emulator, server, or Postgres running.
- *Measured (2026-11-04, the owner's Omarchy machine):* `scripts/android.sh test` passed with hardware acceleration on the Android 14 Google APIs image, which has a real keyboard, with no emulator window: 22 checks and `all ok`, at commit `fadde91`. Real taps and the real back button: first run, a bad address refused, the page loading below the status bar, sign-in, the keyboard shortening the page with the composer above it and typing into it, Send, a message's actions, a thread, back closing the keyboard, thread, and sidebar in turn and then leaving the app, coming back, and the server, session, and message surviving a force-stop.
  - That run found three faults earlier runs could not reach. Opening a thread on a phone raised the keyboard over it, so the first back press closed the keyboard and not the thread: fixed in the web client, with checks in `phone.mjs` and `e2e.mjs`. On a fresh machine `avdmanager` put the device where the emulator would not look. The test also assumed a capitalized button label, which varies with the system theme, and failed when `uiautomator` was killed (status 137) right after writing its file.
- *Measured (2026-11-04, the owner's Mac, Xcode with an iOS 26.5 iPhone 17 simulator):* the iOS app compiles and launches, and `scripts/ios.sh test` passed: first run, a bad address refused, sign-in, the real keyboard, sending with the page's Send button, a message's actions, a thread, and leaving and coming back.
  - That run took about 20 minutes, because XCUITest repeatedly waited a minute for the app to go idle and gave up (`App animations complete notification not received`). In Chromium the page was idle at each of those steps: no animation frames in a loop, timers, or running animations. Whether iOS itself stays busy, which would cost battery, was not measured.
  - By hand on the simulator, typing `Hi` and sending worked with both the Mac's keyboard and the on-screen Send key (a normal Enter, not composing, and the box emptied). A press of the on-screen Send key from XCUITest did not send a longer sentence, twice, and `\n` from `typeText` did not either. The cause is unknown: a longer message by hand was not tried. Left to real use.
  - `cursor: pointer` on `#app` and `.lightbox` on touchscreens, for iOS's taps on plain elements, was added for a known quirk; whether iOS needs it here was not measured. The first iOS runs also found the username hint inside its label, which made the whole sentence the field's accessible name: fixed.
- *Not run:* `scripts/android.sh try` and a plugged-in phone; `scripts/ios.sh open` and a real iPhone; `scripts/mobile-server.sh --lan`.
- *Not run yet:* `gh workflow run mobile` has never run.
- *Not checked:* any real phone; on Android, attaching a file, downloads, Change server in the app, and reactions; a display cutout; VoiceOver and TalkBack; long sessions and memory.

## Web onboarding (join, start a team, invite link)

- *Measured (2026-11-12):* `cargo test -p lazy-web --lib` (new tests for each path, closed and invite-only servers, setup code, the code from a link, the owner's steps, the no-team screen), `cargo clippy -p lazy-web -p lazy-client-core --all-targets` and `-p lazy-web --target wasm32-unknown-unknown`, `scripts/check-core-deps.sh`, and `scripts/test.sh -p lazy-server --test web` (new: registering over the web route sets a cookie with no token in the body, a bad code is `invitation_invalid`, a taken name is `username_taken`). `scripts/build-web.sh` built.
- *Not run:* `scripts/test-web.sh`. Playwright is not installed here (`~/.local/lazy-tools/pw`). `flow.mjs` was rewritten for the new screens (start a team, name it, copy the invite link, join from the link with a preview, a bad code) and has never run.
- *Not looked at:* any screenshot of the new screens, phone width, dark mode, screen reader, or keyboard-only use. The Copy link button (`navigator.clipboard`) and `?invite=` opening were not tried in a browser.

## Web addresses (D51)

- *Measured (2026-11-12):* `cargo test -p lazy-web --lib` (route round trips, forgiving slashes, junk is Home), `cargo clippy -p lazy-web --target wasm32-unknown-unknown`, `scripts/test.sh -p lazy-server --test web` (a path under `/web/` that is no file returns the page with 200 and the policy headers; real files and the API are unchanged). A throwaway server returned 200 for `/web/w/x/c/y` with `curl`.
- *Not run:* `scripts/test-web.sh` (no Playwright here). `flow.mjs` has new steps (address after choosing a channel, reload, Back/Forward, a copied message link opened signed out, a nil-id address) that have never run. The in-app browser could not reach the sandboxed server, so no page was driven by hand.
- *Not checked:* Back closing a thread, the phone shell's back with `thread_pushed`, `?invite=` being replaced after joining, a link into another workspace, a private or deleted conversation, Copy link in a real clipboard, `phone.mjs`, iOS and Android shells loading a deep link.

## Invite by email (D52)

- *Measured (2026-11-13):* `cargo test -p lazy-server --test invitation_email` (7: the link is emailed and the code works once; a link with no email is unchanged; bad addresses and `max_uses` other than 1 make nothing; a failing or missing mailer keeps the invitation and returns `emailed: false`; members cannot send; the per-person limit refuses the third send and makes no invitation), `--lib mail` (HTML escaping, disabled and capture mailers), `--test administration`, `--test onboarding`, `--test throttle`; `cargo test -p lazy-protocol --lib` (a reply without the new fields still parses; the request omits `email`); `cargo test -p lazy-client-core --test admin` (the email carries into the effect, bad input is refused here); `cargo test -p lazy-web --lib`; clippy on the workspace and on `lazy-web` for wasm32; `scripts/check-core-deps.sh`.
- *Pre-existing failure:* `lazy-client-core --test admin refusals_to_register_have_their_own_wording` fails on a clean checkout of the base commit too.
- *Not run:* `scripts/test-web.sh` (no Playwright here). `flow.mjs` has a new step (a bad address is blocked by the browser, a good one on a server with no mail lists "Couldn't email" with its own link while the shared link stays) that has never run. No real SMTP server was used, so delivery, TLS to a provider, and how the message renders in a mail client are unchecked. No screenshot of the new step.
- *Not checked:* desktop and phone clients (not changed), a long address or workspace name in the subject, spam filtering.


## Web side rail critique fixes

- *Measured (2026-11-13):* `cargo test -p lazy-web --lib`, `cargo clippy -p lazy-web -p lazy-server`, `cargo fmt --all --check`. In Chrome (devtools MCP) against the rebuilt client at 1440 and 390 wide, light: closed drawer is `visibility:hidden`, opening it focuses the open row, no touch row under 40px, no horizontal overflow; account menu focuses its first item, ArrowDown/End move, Escape returns focus to the account button; Sign out appears once (account menu); Starred always shows with a hint when empty; desktop "+" is 24px. The detector reports nothing in the rail.
- *Unverified:* the deep-link reload fix (`base-uri 'self'` in `lazy-server/src/web.rs`). The running dev server was not restarted, so a reload of `/web/w/…/c/…` still hangs there. Restart `scripts/run-server.sh` and reload a deep link. Also unchecked: dark mode after the change, a screen reader, very long channel and workspace names, `scripts/test-web.sh` (`flow.mjs` was not run; it may click the removed footer Sign out).

## Workspace settings and branding (D53)

- *Measured (2026-11-13):* `cargo test -p lazy-domain --lib branding` (10: hex parsing, contrast, a stored look round trips, the default renders no CSS, every preset passes validation, the CSS has both schemes and no URL or tag), `cargo test -p lazy-server --test branding` (5, on the test Postgres: an admin's look reaches members and a repeat announces nothing; members are refused and unreadable or malformed palettes are refused; logos are cut to size, versioned, served to members, removed, never reuse a number; bad media, too large, unknown kind, outsiders and anonymous callers; a stranger sees branding on `/v1/server` and the public logo only while `show_on_sign_in` is on), `cargo test -p lazy-web` (38, including: no inline `style` in the settings pages, the menu item for managers), clippy on the changed crates, `cargo fmt --all --check`, `scripts/check-core-deps.sh`, `cargo check --workspace --all-targets`.
- *Observed in Chrome (system Chrome, Playwright, a throwaway server on the test Postgres, dev web build):* Ada opens Workspace settings from the workspace menu; a preset recolors the whole page before saving; a text color that is nearly the page color shows the contrast error; saving re-themes Bob's open page live (data-scheme and `--accent`); uploading a wordmark and an icon shows them in the sidebar (wordmark replaces the name) and as the tab icon; a signed-out page shows the logo and colors when "show on sign-in" is on; a reload keeps the dark scheme from the first frame. Screenshots read: the Midnight preset, the settings page, Bob's branded sidebar, the sign-in screen.
- *Found and fixed by looking:* the page's content security policy blocked an inline `<style>` and `style` attributes, so the first version applied nothing; the color rows overflowed the dialog.
- *Not run:* `scripts/test-web.sh` (no Playwright in `~/.local/lazy-tools/pw`). The new `flow.mjs` step was written to match what the hand-run script did but has not run as part of the whole flow; earlier steps in that flow failed in this run with differently named test users, which is not understood. The full workspace suite (`scripts/test.sh`) has not been run.
- *Not checked:* a screen reader or keyboard-only use of the dialog and the color fields; phone width; Safari and Firefox (constructable stylesheets, `color-mix`); contrast of the status colors on a dark or unusual page color; a very large or very wide logo; two admins editing at once (last save wins); desktop and phone apps (they ignore the look); an upgrade from a cache file in the previous `Workspace` shape (the field has a default, but it was not tried with a real old file).

## Branding for a self-hosted server and for the cloud (D54)

- *Measured (2026-11-13):* `cargo test -p lazy-server --test branding` (8, with three new ones: a brand directory brands the workspace once and never over an owner's edit; a bad directory stops it and changes nothing; the sign-in answers are `no-store`/`noindex`, the public logo revalidates and a member's is immutable) and `--test throttle` (7, one new: the sign-in logos run out with a wait), against the test Postgres. `cargo test -p lazy-web --lib` (40, with a branding file round trip and refusals).
- *Observed in Chrome (system Chrome, Playwright, a throwaway server on the test Postgres started with `LAZY_BRAND_DIR`, dev web build):* a fresh visitor's sign-in page is the seeded dark look with its wordmark at first paint; signing in, then Download branding gives `branding.json` with the logo versions at 0; loading a changed file fills the form and previews the page, and a non-JSON file says "That file is not a Lazy branding file."; after sign-out only `lazy.signin-brand` is left in local storage and the page is still branded; a reload with `/v1/server` blocked still starts in that look; after the owner un-ticks "Show this look on the sign-in screen" and signs out, the page is the built-in look, local storage holds nothing of the brand, and the public logo answers 404. The last case was wrong at first (the page kept its old answer from before the sign-in) and was fixed by asking again at sign-out.
- *Not run:* `scripts/test-web.sh` and a `flow.mjs` step for this (the checks above were a hand-run script); the whole `scripts/test.sh`.
- *Not checked:* the cloud itself (custom hostname, certificates, a CDN in front: only that the responses carry the headers that keep them out of shared caches); an upgrade from a browser holding the previous `lazy.branding` shape; Safari and Firefox; native clients.

## Pages, server side (D55, 2026-11-02)

- *Measured:* `lazy-server/tests/pages.rs` passes 9 tests on the `pages` Postgres instance (:54340), and the 6 `lazy-domain::page` unit tests pass. They cover:
  - create, read, and list, with a blank title and the excerpt;
  - a retried create, including after an edit, and a reused id from another person or with other content;
  - revisions: a repeated save, a stale save, a no-op save, title-only and append saves;
  - the title and body limits, with a body of exactly 1,000,000 characters sent through the request limit;
  - the trash: trash, restore, and purge are idempotent where they should be, and only trashed pages purge;
  - 30-day pruning;
  - channel rules: public but not joined, private and outside, an admin moderating without joining, and a member who leaves;
  - eight simultaneous saves from one revision: exactly one wins.
- *Measured:* with it, `lazy-domain`, `lazy-protocol`, and `lazy-server` pass 764 tests with 0 failures (the migration count pinned in `upgrade.rs` and `log_server.rs` moved to 26).
- *Unverified:* any client, editor, or UI behavior (none exists yet).

## Pages, client core (D55, 2026-11-02)

- *Measured:* `lazy-client-core/tests/pages.rs` passes 11 scenario tests, and the crate passes 839 tests in all. They cover:
  - a channel's list kept, and a failed refresh keeping what was shown;
  - a create repeated with the same page id after an unknown outcome (at most 3 times), and a rejected create shown and not repeated;
  - opening, a failed open, and a late answer for another page dropped;
  - edits unsaved until a save succeeds, one save at a time, and edits made while saving kept and saved next with a new operation;
  - a save of unknown outcome resent with the **same** operation id up to 3 times, then failed with the edits kept;
  - a stale save becoming a conflict that blocks saving until the person reloads;
  - trashing, signing out, and a late answer for a closed page.
- *Unverified:* unsaved edits do not survive a crash or quit yet (open subtask in 8.1).

## Pages, end to end (D55, 2026-11-02)

- *Measured:* `lazy-e2e/tests/pages.rs` passes 3 tests with real clients, a real server and Postgres: create, edit, save and see it from a second person; a stale save becoming a conflict that keeps the edits and `ReloadPage` recovering; and trashing removing a page from the list and closing it.

## Pages, first view (D55, 2026-11-02)

- *Observed:* five offscreen screens (`8a-01` to `8a-05`: list, empty, editing, conflict, narrow) rendered and read. The list, the empty state, the unsaved status, and the conflict state with Reload and a disabled Save look as intended in light and dark.
- *Measured:* with this view added, the same 151 `lazy-ui` tests fail as without it (compared test by test), so none is caused by it. They include 6 in `text_input` and 2 in `tests/administration.rs`, and the `3c-06` scene of the screens example panics ("a search was asked for"); all three were already there.
- *Unverified:* typing, IME, selection, and scaling in the page title and body inputs (the same `TextInput` the composer uses, but not tried in a window); keyboard order in the view; a screen reader.
- *Known rough:* the header cuts the page title short when the status is long, and the title and body inputs have no field look. Both belong to task 8.2.

## Page markdown reader (D55, 2026-11-02)

- *Measured:* `lazy-domain::page_markdown` passes 16 tests, including two property tests (arbitrary text, and text made of markdown punctuation) that read without panicking. They cover headings, marks, links, code spans, soft and hard breaks, nested and task lists (a tight item's text stays before its nested list), tables with alignment, the five alerts and plain quotes, code languages, rules, images with layout fragments, raw HTML kept as text, nesting folded at 16 levels (500 nested quotes), and the 20,000-block limit. `check-core-deps.sh` passes.
- *Unverified:* reading time on a page near the 1,000,000-character limit.

## Page preview and the pages view's behavior (D55, 2026-11-02)

- *Measured:* `lazy-ui/tests/pages.rs` passes 8 tests on GPUI's test platform with real key and mouse events and the real core: the sidebar entry asks for the channel's pages and Escape closes it; an empty channel and a failed load (with Try again); New page asks for a create in this channel; an opened page fills the title and body inputs and shows the preview beside them; typing marks the page unsaved and sends nothing until Ctrl+S, which sends one save naming revision 1 and the typed text; a conflict offers Reload, keeps the person's words, and Reload refills the inputs; someone who cannot write (an archived channel) gets the reader with no inputs, Save, or trash; Back closes the page and Move to trash asks the core. `page_preview` passes 3 unit tests on how inline runs, byte lengths, and links are laid out.
- *Unverified:* how the preview looks (no screens rendered for it yet), typing through a real input method, selection, scaling, and a screen reader. The preview is not tried on a long page, and it is redrawn from the text on every change (cached only when the text is unchanged).



## Autosave and saving on close (D55, 2026-11-02)

- *Measured:* `lazy-client-core/tests/pages.rs` passes 14 tests, 3 new: closing a page sends edits that were not saved (once, with the base revision, and the late answer is not repeated); nothing is sent when there are no edits, a save is already on its way, or the page is in conflict; trashing a page with unsaved edits does not send them. `lazy-ui/tests/pages.rs` passes 10 tests, 2 new, with a fake clock: no save at 500 ms, an edit restarts the wait, one save at 800 ms after the last edit, typing during a save is saved when it settles, one save at a time, and a refused save is not asked again until the next edit.
- *Unverified:* the real 800 ms feel in a window; quitting the app or closing the window with unsaved edits (no guard yet); a failed save on close is lost without notice.

## Formatting keys in the page body (D55, 2026-11-02)

- *Measured:* `lazy-ui/tests/pages.rs` passes 11 tests, 1 new: with the body input focused and the whole text selected, the platform's bold key makes `**word**` and again takes it off, italic makes `_word_`, code makes `` `word` ``, and strikethrough makes `~~word~~`, and the core holds the typed text. The input's markers are now an option (`FormatMarkers`): messages keep `*`, `_`, `~` and no code key, so the composer is unchanged; `text_input` shows the same 94 passing and 6 failing as before.
- *Observed:* the 6 failing `text_input` tests (also failing without any pages work) include ones that send `ctrl-` keys, which this input binds as `cmd-` on a Mac; that may explain some of them. Not investigated further.
- *Unverified:* the keys through a real window and input method.

## Page history, server side (D55, 2026-11-02)

- *Measured:* `lazy-server/tests/pages.rs` passes 17 tests on the `pages` Postgres instance, 8 new for versions: the first edit keeps the page as it was and later edits within the interval keep nothing; after the interval the next edit keeps again, newest first, with a body on read; an edit that changes nothing keeps nothing; a page equal to its latest version is not kept again; a version says who wrote what it holds (two people); with 100 versions kept, one more removes the oldest; a restore makes the version current, keeps the replaced state as `pre_restore`, can itself be undone, repeats safely for the latest operation, and is `stale_revision` for an older one or a wrong base; a version of another page is `not_found`; restoring what the page already says makes no revision; a person who reads a public channel without joining sees the history but cannot restore; a private channel's history is hidden from outsiders; a trashed page cannot be restored into; removing a page for good removes its history. `upgrade` and `log_server` pass with the migration count at 27.
- *Unverified:* the cost of keeping a version of a page near the 1,000,000-character limit on every fifth minute of editing.

## Page history, client (D55, 2026-11-02)

- *Measured:* `lazy-client-core/tests/page_versions.rs` passes 7 tests: the history asked for once and kept newest first (and a failure shown with the page still open); choosing a version loads its text and a late answer for a version no longer chosen is dropped; a restore sends the chosen version at the page's current revision, refuses until its text is here and while only one runs, replaces the page, and asks for the list again; a restore is refused while the page has unsaved edits (which stay untouched) or a save is on its way; an unknown outcome is sent again with the same operation id up to 3 times, then shown with the version still chosen, and trying again is a new operation; a stale restore says the page changed; and the history ends when its page is closed, trashed, reloaded, or replaced by another. `lazy-e2e/tests/pages.rs` passes 4 tests, 1 new: two saves with the first version aged past the interval give two versions; the newest shows "first words"; restoring it makes revision 4 and keeps "second words" as `pre_restore`.

## Page history, view (D55, 2026-11-02)

- *Measured:* `lazy-ui/tests/pages.rs` passes 17 tests, 6 new for history, and `page_history` passes 3 unit tests (versions grouped under Today, Yesterday, and a dated heading, newest first; the day follows the person's time zone; empty list and the words for each reason). The view tests: the History button asks for the versions and a row appears per version; a click asks for the text and shows it read-only with a banner while the page's inputs go away, and Back to current returns; Escape peels a chosen version, then the history, then the page, then the list; Restore asks to confirm, Cancel sends nothing, Restore sends one request naming the version and the page's current revision, and the answer replaces the page and the inputs' text; with unsaved edits the restore button is disabled and says why; someone who cannot write can read the history but has no restore button; a failed history and an empty one say so.
- *Failed, and fixed:* after a restore the text inputs kept the old text, because they were refilled only when a different page opened. They now follow the core's text whenever the two differ (a page that has just arrived, a reload, or a restore), without touching the caret when they match.
- *Unverified:* how the history looks and reads (no screens rendered, by decision, until the feature work is done), the aside's width in a narrow window, a screen reader on the version rows.

## Page notes, server side (D55, 2026-11-02)

- *Measured:* `lazy-domain::page` passes 10 tests (4 new: text and quote limits, who may do what to a note, a reader who cannot edit, an admin moderating). `lazy-server/tests/pages.rs` passes 28 tests on the `pages` Postgres instance, 11 new for notes: a note on a quote with a default assignee, trimmed text, and listing oldest first with replies; a retried create and a reused id (other words, another person, another page) as a conflict; empty words, empty or oversize quote, a backwards range, and oversize text refused; a public channel the person has not joined (read, not add or answer), a private channel hidden from outsiders, and an assignee who cannot read the channel refused; the author and the assignee changing a note (the assignee handing it on) and nobody else, and an empty change leaving it alone; completing records who, is idempotent and keeps the first person, and opening clears it; replies retried safely, refused once the note is done (a retry of an earlier reply still answers); removing replies and notes by author or admin, with replies going with their note; the inbox listing what is assigned, newest first, with an open count that ignores which list was asked for, leaving out trashed pages and unknown workspaces, and channels the person left; removing a page for good removes its notes and replies. `upgrade` and `log_server` pass with the migration count at 28.
- *Unverified:* the inbox on a workspace with thousands of notes (it reads at most 500 per person per workspace).

## Page notes, client (D55, 2026-11-02)

- *Measured:* `lazy-client-core/tests/page_notes.rs` passes 10 tests, and the crate passes 859 in all. They cover: a page asking for its notes when it arrives; a refresh keeping the notes that are showing and a failed refresh saying so (a failed first load is a failure); adding sending one create naming its own id and showing nothing until the server answers; a change of unknown outcome sent again unchanged up to 3 times and then reported; a refusal shown, leaving the note as it was, and the next change clearing it; finishing, changing and answering replacing the note as the server returns it; removing a reply or a note, and a note that is already gone counting as removed; notes ending with their page and a late answer ignored; the inbox listing open then finished notes, a late answer for the other list not taken for this one but still updating the count; a failed inbox shown; a bootstrap asking for each workspace's open count; and a change to a note refreshing the count. `lazy-e2e/tests/pages.rs` passes 5 tests, 1 new: two real clients, a note assigned across them reaches the assignee's inbox with a count of one, the assignee opens the page, answers and finishes it, the count falls to 0, the author sees the reply and who finished it, and the finished list has it.
- *Failed, and fixed:* the simulation in `lazy-client-core/tests/simulation.rs` panicked on the open-count request a bootstrap now makes (it models timelines, not notes); it now ignores it. A refresh of a page's notes first reset the list to empty and loading, so the notes would have flickered away; it now keeps them.
- *Unverified:* nothing tells an assignee they were given a note; the count refreshes on bootstrap, on opening the inbox, and after the person's own changes, not when someone else assigns a note.

## Moving and searching pages, server side (D55, 2026-11-02)

- *Measured:* `lazy-server/tests/pages.rs` passes 33 tests on the `pages` Postgres instance, 5 new: a move puts the page in the new channel's list (not the old), makes a revision, takes its notes and history along, and repeats safely; a move is `stale_revision` for an older revision, makes no revision to the channel it is in, is refused for a public channel the person has not joined and for a page they cannot write, is `not_found` for a private channel they cannot see or one that does not exist, and is refused for a page in the trash; search finds pages by body words and by part of a title with a title match first, returns a row like a list's, finds nothing for blank or unmatched text; it leaves out trashed pages and channels the person cannot read, treats `%` and `_` as plain characters, is `not_found` for a workspace the person is not in, and returns at most the limit (25 by default, 3 when asked). `upgrade` and `log_server` pass with the migration count at 29.
- *Unverified:* search speed on a workspace with thousands of pages of a million characters each; the generated column makes every update of a large page reindex it.

## Page notes, view and inbox (D55, 2026-11-02)

- *Measured:* `lazy-ui/tests/pages.rs` passes 25 tests, 8 new: the notes panel lists notes, keeps the page editable beside it, and Done, Delete and a reply's Remove ask the core for exactly those changes to that note; the panel closes with its button and with Escape (the page stays open); a note is made from the selected words (Cmd/Ctrl+A then Cmd/Ctrl+Alt+M), sending one create with the quote, its byte range 0 to 16, the typed words, and no assignee, and with nothing selected it says what to do; Cancel sends nothing; Reply sends the words on Enter and Escape abandons them; a failed load offers Try again, and a refused change is said while the note stays as it was; History and Notes never share the aside; the sidebar entry shows a badge from the open count, opens the inbox and asks for it, Done is asked for from where the note stands, the finished list is its own request, an empty list says so, and Go to page opens the channel's pages and asks for the page; Escape closes the inbox and opening another view closes it. `lazy-client-core/tests/page_notes.rs` passes 11 tests, 1 new: a note is finished from the inbox with no page open, a refusal is shown in the inbox and the next change clears it, and with the finished list showing a change asks for that list again. `lazy-domain` `page_markdown` passes 17 (new: `plain_text`), and `page_preview` and `page_history` pass 11 unit tests (new: highlighting splits runs where a quote is found, joins overlaps, skips misses, and keeps characters whole). The whole `lazy-ui` suite fails the same 151 tests as before any of this work.
- *Unverified:* how the panel, the highlights, and the inbox look (no screens rendered, by decision, until the feature work is done); typing through a real input method into the note fields; a note whose quote crosses a paragraph is not highlighted; reassigning a note from its card has no control yet.

## The trash, moving, and searching pages, client (D55, 2026-11-02)

- *Measured:* `lazy-client-core/tests/page_tools.rs` passes 8 tests: the trash asked for, kept apart from the list, a restore moving a page to the list and a removal (or one already gone) emptying the trash; a failed change in the trash said on the list with the page still there; a move sent at the page's revision to the chosen channel, one at a time, the page changing channel in both lists and staying open; a move refused for the channel the page is in and for unsaved edits (which stay); an unknown outcome sent again with the same operation up to 3 times, then shown, and trying again a new operation; a stale move said, and a closed page's late answer ignored; a search asked for each new text (the same text asks nothing), the earlier results kept while the next is on its way, an answer for earlier text dropped, a failure shown, blank text ending it; and sign-out forgetting all of it. `lazy-e2e/tests/pages.rs` passes 6 tests, 1 new, through a real server: a page found by a word of its body, moved to a new channel, trashed, listed in the trash, restored, trashed again and removed for good (no row left). The core crate passes all its tests.
- *Failed, and fixed:* the end-to-end test first asked for the trash at the same moment as it trashed the page, so the list could arrive empty; it now waits for the trash to finish.
- *Unverified:* the search typed live (how often to ask while someone types); the days left in the trash (shown by the view, not here).

## The trash, moving, and searching pages, view (D55, 2026-11-02)

- *Measured:* `lazy-ui/tests/pages.rs` passes 31 tests, 6 new: the Trash toggle asks for the channel's trash, shows each page with its days left, Restore asks at once, Delete forever asks to confirm and Keep sends nothing, the confirmed removal sends one request, and the emptied trash says so with the restored page back in the list; the search box asks 250 ms after the last keystroke (not while typing), shows a loading state and then a row per hit, a hit in this channel opens here and ends the search, nothing found says so, and clearing the text ends the search at once; a hit in another channel selects that channel, shows its pages, and asks for the page; Move lists only the other channels, sends one request naming the page, the chosen channel and the page's revision, closes the menu, and keeps the page open when answered; with unsaved edits a move sends nothing; a reader has no Move button.
- *Failed, and fixed:* opening a page from another channel while the pages were already showing left the shell believing the pages were for the old channel, so it closed them as soon as the channel changed. It now records the new channel in that case.
- *Unverified:* how these look (no screens, by decision); how the 30-day count reads near the boundary (it is whole days from the time trashed, in the person's clock); the search typed fast in a real window.

## Reassigning notes, and the badge catching up (D55, 2026-11-02)

- *Measured:* `lazy-ui/tests/pages.rs` passes 32 tests, 1 new and 1 reworked: a new note can be for the person or another member and the choice reaches the request; Assign on an existing note shows the choices with the current one marked, choosing it again sends nothing, and choosing someone else sends one change naming only the assignee. `lazy-client-core/tests/page_notes.rs` passes 12 tests, 1 new: the open count is asked for again every 5 minutes on the clock (not on the first tick or sooner), once per window.
- *Unverified:* nothing tells an assignee at the moment a note is assigned; they see the badge change within 5 minutes or on opening the inbox.

## The slash menu, and Enter in the page body (D55, 2026-11-02)

- *Measured:* `lazy-ui` `page_commands` passes 5 unit tests: the trigger is a `/` at the start of a line (indented is fine, mid-line, a path, a fenced code block, a long query and a position inside a character are not), matching ranks a label that starts with the text, then a word, then containing (keywords included), applying replaces the slash and what followed with the markdown and puts the caret inside a code block, and every command's markdown reads back through the page reader as the block it names. `lazy-ui/tests/pages.rs` passes 36 tests, 4 new: a slash opens the menu, typing narrows it, Down and Enter write the third heading in place of the slash and the word (the core has the text, so it is saved); a slash mid-line opens nothing, a keyword finds Task list and a click writes it, Escape closes the menu and leaves the page and the text, and a word with no match shows nothing; a code block puts the caret on the line between the fences; and Enter writes a new line.
- *Failed, and fixed:* Enter in the page body did nothing: the text input submits on Enter by default (right for the composer), and the body never changed that. The body now uses Cmd/Ctrl+Enter for submit, so Enter writes a line break. Found by the slash-menu test, which typed a second line.
- *Unverified:* where the menu sits (it is under the body, not at the caret); the caret after choosing a command in a real window; arrow keys moving the caret out of the menu without typing (the menu closes on the next edit).

## Links to pages and the link key (D55, 2026-11-02)

- *Measured:* `lazy-domain::page` passes 11 tests (new: a page link round trips and nothing else is one). `lazy-ui` `page_commands` passes 9 unit tests (4 new): an `@` that starts a word asks for a page (and the caret decides how much was typed), an email address, a second word, a doubled `@`, a fenced block, an over-long query and a position inside a character do not; a link is written for the words and the address (brackets in the words escaped, an address with spaces or parentheses bracketed) and reads back through the page reader with that address; unusable addresses (`javascript:`, `data:`, `ftp:`, no scheme, angle brackets, a line break) say why. `lazy-ui/tests/pages.rs` passes 40 tests, 4 new: the link key opens a bar, a bad address says why and writes nothing, a good one wraps the selected words and the core has the text, Escape abandons the bar; an `@` offers the channel's other pages (not the one being written), Down and Enter write a link to the chosen one, typing goes on after it, and an email address opens nothing; text after the `@` searches the workspace after a pause, shows the hits (never the current page), a click writes the link and ends the search it started, and Escape closes the picker leaving the text; a page that arrives in another channel than the one showing takes the view there.
- *Failed, and fixed:* after Add link reported a bad address, the keyboard stayed on the button, so the address could not be corrected by typing; it now returns to the address field.
- *Unverified:* a click on a page link in the drawn preview (the drawn text has no test hook; the handler it calls, and the parsing, are covered); where the pickers sit (under the body, not at the caret).

## Code blocks: color and Copy (D55, 2026-11-02)

- *Measured:* `lazy-ui` `page_highlight` passes 8 tests including a property test (arbitrary code in any listed language scans without panicking, with ranges inside the code, on character boundaries, and apart): Rust keywords, numbers, strings and comments; a keyword inside a longer word, inside a string, or in a comment is not marked; strings end at their quote, an escape, or (unclosed) their line, and a template string spans lines; every named language and its aliases is known and unknown ones are plain; a diff marks added, removed, header and hunk lines; XML marks tags and comments; SQL keywords match in any case. `page_preview` passes a test that the pieces cover the code in order. `lazy-ui/tests/pages.rs` passes 42 tests, 2 new: each code block's Copy button puts exactly that block's code on the clipboard (two blocks, both orders), and a person who can only read the page can copy too.
- *Unverified:* how the colors look and whether they have enough contrast in both themes (they reuse the theme's accent, success, warning, danger and faint-text colors, none checked against the code background); highlighting a page with very long code blocks; no language picker (the language is typed after the fence).

## The format bar (D55, 2026-11-02)

- *Measured:* `lazy-ui/tests/pages.rs` passes 44 tests, 2 new: with the text selected, each of Bold, Italic, Strike and Code wraps it in the page's markers and pressing it again takes them off, the core holds what the buttons wrote (so it is saved), and Link and Note open the link bar and the notes panel; a reader has no bar. `TextInput` gains `wrap_selection`, the same operation the formatting keys use.
- *Unverified:* the bar's look; it is a row above the body rather than a toolbar floating at the selection.

## Closing the window with unsaved edits (D55, 2026-11-02)

- *Measured:* `lazy-ui/tests/pages.rs` passes 47 tests, 3 new: with no page open, or a page with nothing unsaved, the window may close at once; with unsaved edits a close is refused and one save is asked for, typing while that save is on its way is saved too, and the window closes by itself when the last answer lands; a refused save (a stale revision) keeps the window open, and edits that cannot be saved hold a close up once and the second try closes. The desktop crate's `window_state` tests still pass with the new hook.
- *Unverified:* in a real window and on quit paths other than closing the window (the Quit menu item, Cmd+Q, the OS shutting down); nothing is shown at the moment a close is held up beyond the page's own status.

## Files on pages, server side (D55, 2026-11-02)

- *Measured:* `lazy-server/tests/pages.rs` passes 42 tests on the `pages` Postgres instance, 9 new: a file on a page in a private channel is stored, read by its members (bytes equal) and not by an outsider, and a picture gets its size and a thumbnail; 60 page files are uploaded where a person may have 50 waiting to be sent, a message cannot take one for its own (`not_found`), and the cleanup that expires unsent files leaves them; an upload is `forbidden` for someone who can read a public channel without joining it and for a page in the trash, `not_found` for an outsider of a private channel and a page that is not there; a retried upload is the same upload (one file) and the same id with other bytes, another person, another page, or as a message's file is a conflict; the library lists newest first with the page and channel, filters by part of a name in any case and by picture or not, treats `%` as a character, leaves out files on trashed pages and in channels the person cannot read, and a workspace the person is not in is not found; whoever is in the channel removes a file and a person who only reads it cannot, the download and the listing stop, the cleanup removes the row and the bytes, and a message's file is not a page file; files follow a page that moves (a person outside the new private channel can no longer read them); removing a page for good, by hand or by the 30-day prune, removes its files and no others. The existing `attachments` (24), `search` (20), `upgrade` (10) and `log_server` (2) tests pass with the migration count at 30.
- *Unverified:* uploading a 25 MiB file to a page over a slow connection (it uses the existing path); no limit on how many page files one person may add.

## Files on pages, client core and runtime (D55, 2026-11-02)

- *Measured:* `lazy-client-core/tests/page_files.rs` passes 7 tests: a file is sent to the open page with a new id and shown uploading, then done with what the server decided, and only a finished upload can be dismissed; nothing is sent with no page open or for a page in the trash; an unknown outcome is sent again unchanged up to 3 times and then reported; a refusal, an oversize file (named in megabytes with the limit), and an unreadable file each say why and are not sent again; closing the page forgets its uploads and a late answer changes nothing; the library is asked for, a new search asks again and the same one asks nothing, an answer for an older search is dropped, a failure is shown and closing forgets it; a removed file leaves the library, one already gone counts as removed, and a refusal is shown with the file kept. The crate passes all its tests. `lazy-e2e/tests/pages.rs` passes 7 tests, 1 new, through a real server: a file read from disk and pasted bytes are both stored (the server decides types from bytes, so a "png" that is not a picture is kept as plain data), a second client sees them in the library, searches by name and kind (a document search finds the text file, a picture search finds none), and removal takes the file out of the library and marks it deleted.
- *Unverified:* a 25 MB file read whole into memory; progress while a file uploads (there is none).


## Files on pages, UI (D55, 2026-11-02)

- *Measured:* `lazy-ui/tests/pages.rs` passes 54 tests, 7 new: a finished upload is written at the caret (a link on its own line for a document, an image with brackets escaped for a picture) and the core's body matches; a failed upload says so and goes when dismissed, writing nothing; the slash "Attach file" removes the slash text and the format bar has a File button; a page's picture is asked for once, shows "Loading" and is drawn when it arrives, and a failed one says so; the library opens with the toggle and asks for files, lists them, the Pictures filter asks again for pictures, Delete asks first and Keep cancels, Remove sends the removal, and the toggle returns to the pages; a library that failed to load says so. `clippy -p lazy-ui --all-targets` is clean.
- *Unverified:* the native file picker and save dialog (tests send the inputs they produce), real pictures on screen (no screenshots yet, by instruction), drag and drop, Go to page and Download buttons (not clicked in tests), and pasting files from the system clipboard.

## Audit log, app scopes, and MCP (D55, task 8.8, 2026-11-02)

- *Measured:* `lazy-server/tests/pages.rs` passes 46 tests on the `pages` Postgres instance, 4 new: every kind of change is recorded newest first with the actor, two saves in a row by one person are one entry while another person's save and a save after eleven minutes are new ones, a save that changes nothing records nothing, a purged page is still named, a file added and removed are recorded; only admins and owners read the log (a member is `forbidden`), it pages by cursor and filters by page; entries older than a year are pruned. `lazy-server/tests/mcp.rs` passes 4 tests over HTTP: in the 2026-07-28 revision a mismatched `Mcp-Method` header or `_meta` version is 400 with `-32020`, an unknown version is 400 with `-32022` and the supported ones, an unknown method is 404 with `-32601`, and `server/discover` answers; the older revisions' `initialize` is answered (a version it does not have gets the newest it has), a notification is 202 with no body, `GET` and `DELETE` are 405, and a batch and junk are 400; no token, a session token and a bot token without the scope are refused, `tools/list` shows only the tools the scopes allow and a call outside them is a tool error naming the scope; with `pages:write` a bot creates a page (the same `page_id` again is the same page), appends, is told `stale_revision` for an old revision, fetches, searches, lists, lists and restores versions, adds, lists and completes a note, and trashes, and a person in the channel sees the page; a private channel's page the bot is not in is `not_found` and not found by search; bad arguments are `invalid_request`. `lazy-client-core/tests/page_audit.rs` passes 3 tests, `lazy-ui/tests/pages.rs` passes 56 (2 new: a member's Activity button does nothing; an admin's asks, shows the list without the search box, asks for older entries, and goes back), and `lazy-e2e/tests/pages.rs` passes 8 (1 new, through a real server). Server `upgrade` (10), `log_server` (2), `apps` (2), core `apps` (5) and the UI `app_flow` (12) tests still pass with 31 migrations and the new scopes. Clippy is clean for the server, core, domain and UI.
- *Observed by reading the specification:* the MCP revisions, headers, error codes (`-32020`, `-32022`, `-32601`, `-32602`) and result shapes (`resultType`, `isError`, `structuredContent`, `ttlMs`, `cacheScope`) come from modelcontextprotocol.io's 2026-07-28 pages as returned by the documentation service on 2026-11-02.
- *Unverified:* a real MCP client (Claude, an inspector) talking to the endpoint, the Server-Sent Events response form (not offered), the `Accept` header (not checked), a client that expects a session id, the audit log on a large workspace, and the Activity view on screen (no screenshots yet, by instruction).

## Unsaved page edits kept on disk (D55, task 8.1, 2026-11-02)

- *Measured:* `lazy-client-core/tests/page_drafts.rs` passes 5 tests: the open page's unsaved edits are handed to the runtime as they change (once per change, nothing for an input that changes nothing) and let go once saved or typed back to the saved text; edits kept from before come back as unsaved edits on the same revision, as a conflict (edits kept, nothing sent, the starting revision kept as they change) when the page has moved on, and are dropped when equal to the page; other pages' drafts are left alone; a page closed with edits keeps its draft until the send that carries them lands. `lazy-client-runtime` store tests pass (40): a drafts file written before pages loads and keeps its other contents beside the page edits (tested with a file in the previous shape), at most 20 pages and 3 MiB of text are kept and a page that does not fit is left out whole. `lazy-e2e/tests/pages.rs` passes 9 (1 new): a client quits with edits unsaved, starts again with the same profile and the words are back as unsaved edits; after another person saves the page meanwhile, they come back as a conflict beside the other person's text. The whole `lazy-client-core` suite passes.
- *Unverified:* a hard kill (the e2e quit flushes pending saves; a write is debounced, so a crash within the debounce window loses the last moments of typing), pages larger than 3 MiB of text (not kept), and how the conflict reads on screen (no screenshots yet, by instruction).

## The language of a code block (D55, task 8.2, 2026-11-02)

- *Measured:* `lazy-ui` unit tests (13 in `page_commands`) find the fenced block that holds the caret (on its fences too; a block that is never closed runs to the end; four ticks hold a three-tick line; an indent is kept) and rewrite only its opening line, and every language offered is one the preview colors. `lazy-ui/tests/pages.rs` passes 57: outside a code block the Language button says so, inside one it lists the languages, choosing rewrites the opening line (rust, then python, then plain text), the core body matches (so it is saved), and typing goes on at the caret. Persistence effects are filtered out of that file's effect log.
- *Unverified:* the list on screen (the menu's height was found by a click landing outside it in a test, then raised; no screenshots yet), and a floating toolbar at the selection (the format bar is a row above the body).

## Phase 8 gate (D55, 2026-11-02)

- *Measured:* `cargo fmt --all --check` clean; `scripts/check-core-deps.sh` ok for domain, protocol and client-core; `cargo clippy --workspace --all-targets` has one warning, in `lazy-client-runtime/tests/updates.rs` (not touched by this work). The full `cargo test --workspace --no-fail-fast` ran on the `pages` Postgres instance (not the standard `scripts/test.sh` instance, which another checkout uses): about 2,885 tests passed. One failure was mine and is fixed: `lazy-server/tests/log_audit.rs` (a tracing call in `page_files.rs` was not in the reviewed form); it passes now.
- *Failures that remain, not shown to be caused by this work:* about 150 in `lazy-ui` (the same class as the 151 counted before the work: `text_input`, `administration`, and tests that type through the real composer), 4 in `lazy-e2e/tests/gui.rs` (a GUI client's typed message never reaches the other: the same typing path), and the `3c-06` scene. Not run against the base commit this time (the disk was full once and a second build was not affordable), so "pre-existing" rests on the earlier baseline comparison and the matching failure class. `lazy-e2e` `lifecycle` and `emoji` each failed once under load (timeouts) and passed when rerun alone.
- *Unverified, not built:* a desktop notification when a note is assigned; IME, selection and scaling in the page editor; a floating toolbar at the selection; screens of any page view (none were rendered, by instruction; render with `scripts/screens.sh 8a-` and add scenes for the library, activity and language list); a real MCP client; the Linux install and long-session behavior of the page editor.

## Phase 8 follow-up: base comparison and screens (D55, 2026-11-02)

- *Measured, against `main` (ecc48eb) built in a throwaway worktree:* `lazy-ui/tests/search.rs` fails the same 41 of 45 tests there and here (identical list); `lazy-ui/tests/administration.rs` fails 2 there; `lazy-e2e/tests/gui.rs` fails 3 there (`format_edit_and_delete`, `exchange_messages`, `searches_and_opens`). Here `hold_a_thread` also failed, but it fails on `main` too when run alone, so it is order-dependent in the base. The GUI and `text_input` failures are therefore pre-existing, not from this work.
- *Observed (read the PNGs from `scripts/screens.sh 8a-`):* the pages list shows the new Activity, Files and Trash buttons in the header with the search box under it; the editor shows the format bar (Bold, Italic, Strike, Code, Link, Language, File, Note) over the source with the preview beside it. Nothing overlapped at 2200x1400.
- *Not seen:* the Files library, the Activity view, the language list, pictures in the preview, and the restored-edits conflict (no scenes exist for them). The Activity button is shown to members too (it does nothing for them).
- *Still not done:* a desktop notification for assigned notes; IME, selection and scaling by hand; a hard-kill test of the page drafts; a real MCP client.

## Page screens, second pass (D55, 2026-11-02)

- *Observed (PNGs from `scripts/screens.sh 8a-0`, three new scenes `8a-06` to `8a-08`):* the Files library lists name, size and page with Go to page, Download and Delete, and All/Pictures/Documents above it; the Activity view (dark) reads "Bob Okafor edited “Launch checklist”" with the time and an Older button; the language list opens under the format bar with the current language (Rust) highlighted, beside a preview with the colored block, its language label and Copy. No overlap or clipping at 2200x1400; the language list scrolls past Shell.
- *Not seen:* pictures drawn in the preview (a scene needs a decoded image), and the restored-edits conflict after a restart (the earlier conflict scene shows the same state).

## Durability without a clean quit, and the MCP endpoint over a real server (D55, 2026-11-03)

- *Measured:* `lazy-e2e/tests/pages.rs` (10 tests) has a test where a client types into a page, waits past the 400 ms save delay, and is dropped without `stop` (no flush); a new client on the same profile opens the page and the words are there as unsaved edits. A kill inside the 400 ms window is not covered and would lose that last typing.
- *Observed:* the real `lazy-server` binary on a scratch database, driven with `curl`: register, make an app with page scopes, join `#general` as the bot, then over `POST /v1/bot/mcp` an `initialize` (2025-06-18) answered, `create_page` made a page and `search` found it. `curl` is not an MCP client; no real client (Claude, an inspector) was tried.

## Desktop notification for assigned notes (D55, task 8.5, 2026-11-03)

- *Measured:* `lazy-client-core/tests/page_notes.rs` (13): the first open count says nothing, the same or fewer says nothing, a rise says how many are open, and nothing is said while the inbox is open. `lazy-desktop` (36): `NotifyNotes` shows one "Notes" notification ("1 note needs your attention" / "3 notes need your attention") that a newer one replaces by tag, is not forwarded to the runtime, and a click maps to `Input::OpenNoteInbox`. Core simulation (17) and clippy pass.
- *Unverified:* the notification on a real display (macOS center, a Linux daemon, Windows), click to open there, and the delay: it can be up to 5 minutes after the note was assigned, since nothing is pushed.

## Every failing test, compared with the base (D55, 2026-11-03)

- *Measured:* `cargo test -p lazy-ui -p lazy-e2e --no-fail-fast` on `main` (ecc48eb, throwaway worktree) failed 188 distinct tests; on `pages` (2e47da5) 181. No test fails on `pages` that does not also fail on `main` (the list of tests failing only on `pages` is empty). The 7 that fail only on `main` are timeouts in `lazy-e2e` (`deleting_removes_a_message...`, `a_restarted_client_does_not_notify...`, `autocomplete_offers_only_people...`), which come and go under load. So every remaining failure in these two crates is pre-existing.

## A real MCP client (D55, 2026-11-03)

- *Observed:* the official MCP Inspector CLI (`npx @modelcontextprotocol/inspector --cli`, Streamable HTTP, bearer bot token) against the real `lazy-server` binary on a scratch database: `tools/list` returned the tools the token's scopes allow, and `tools/call create_page` made a page and returned it with `structuredContent`. This replaces the earlier "no real client" note; Claude itself as a client was not tried.

## Inbox and Wiki names, one-column page editor (D55, 2026-11-03)

- *Measured:* `cargo test -p lazy-ui --test pages` (57) and `lazy-desktop` (36) pass after the rename (sidebar "Wiki" and "Inbox", Inbox header, toast "Inbox") and the editor rewrite: one centered column with a large title, a 44 px bar (back, channel, status, Notes, History, Preview, "…" with Move and Move to trash), no Save button (autosave and Cmd+S stay), a Preview toggle (Cmd+Shift+P) instead of the split pane, a body that grows with its text, a format bar that offers Language only inside a code block, list tabs (Pages, Files, Activity, Trash). A new page opens with the caret in its title; leaving it empty sends it to the trash.
- *Observed:* scenes `8a-01` to `8a-08` rendered offscreen and read (list, editing, conflict). The narrow, dark and code-language scenes were rendered, not read.
- *Unverified:* IME, selection and scaling in the title and body; screen reader order of the new bar and tabs; the discard-empty-page path and title focus (no test yet); a toast on discard (none shown).

## Spaces (D56, 2026-11-16)

- *Measured:*
  - On the `pages` Postgres instance (:54340), after merging `main` and `web-onboarding-paths`:
    - `lazy-server` `--test pages` (46) and `--test spaces` (7), covering every cell of the visibility and role table, personal spaces, the last manager, deleting, audit, and departed members;
    - `--test mcp` (4), now with `list_spaces`;
    - `lazy-domain` (227);
    - `lazy-client-core` page tests and `--test spaces` (3);
    - `lazy-e2e --test pages` (11), including a private space with an editor, a viewer, and an outsider;
    - `lazy-ui --test pages` (56).
  - All pass.
  - The whole workspace (`cargo test --workspace --no-fail-fast`, without nextest): 3,059 passed, 159 failed in 28 binaries.
  - The failures are the same, binary by binary and count by count, on a clean checkout of the commit before this work (`f46bff4`). `lazy-ui --test commands` fails the same 22 on a clean `web-onboarding-paths`. They are not from spaces. Most of them look for the sidebar's Menu button, which macOS does not draw (it has the native menu bar).
  - The others:
    - `lazy-server --test log_audit` (`main.rs` `println!`, `admin.rs` `%error`, both from `web-onboarding-paths`);
    - `lazy-client-core` `admin` and `behavior` (one each);
    - `lazy-e2e` `emoji` (1) and `gui` (2).
- *Unverified:* whether these failures also happen on Linux, where CI runs.

## Pages on the web and the page editor (D57, 2026-11-16)

- *Measured:*
  - `cargo test -p lazy-web` passes 53 tests, covering:
    - wiki and Markdown views
    - addresses
    - UTF-16 and byte offsets
  - Clippy is clean for wasm.
  - `crates/lazy-web/tests/browser/pages.mjs` passes all 10 steps in headless Chromium against a real server on the `pages` instance. Four people:
    - a private space with an editor, a viewer, and an outsider
    - a page written in the editor, with its marks hidden
    - the editor writing by address
    - the viewer reading only, and the outsider refused
    - a conflict, recovered with "Load their version"
    - unsaved edits brought back after a reload
    - a task box ticked that stays ticked
    - a note for Bob that reaches his inbox
    - trash and restore
  - The editor walk-through, light and dark, passes 11 steps:
    - the live styling
    - marks hidden off the caret line and faint on it
    - Mod-B
    - the slash menu
    - `@` page links
    - note marks
    - no content-security-policy errors once `style-mod` was replaced
- *Observed:* screenshots of every wiki place and the editor, read in light and dark at 1360 px and the inbox at 390 px.
- *Failed, not from this work:* the browser suite's `flow.mjs` fails before its first step on this Mac. It fills the sign-in fields before the card redraws after the server check, so it never signs in. A clean `web-onboarding-paths` (`c851aba`) fails the same way. With a wait for the page to settle (a scratch copy only), 7 steps fail on both the clean base and this branch, the same 7:
  - notifications
  - signing out
  - starting a team
  - the invite link
  - a bad code
  - a copied message link
  - workspace settings

  `scripts/test-web.sh` also used `${user^}`, which macOS's bash 3.2 cannot run; it now works there.
- *Unverified:*
  - IME composition and screen readers in the editor
  - pasting and dropping files into a page in a browser
  - a page's pictures drawn in the editor
  - Firefox and Safari
  - the phone shells
  - a page of thousands of lines
