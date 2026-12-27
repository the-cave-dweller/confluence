# Confluence, Qt interface

The interface for Plasma (desktop and Mobile), LXQt and Lomiri. It is a second
client of the same daemon as the GTK one (`crates/confluence-app`), with the
same functions and the same settings. It holds no accounts or messages itself.

## Build

Needs Qt 6.8 or later, CMake 3.22, a C++20 compiler and Python 3.

    cmake -S qt -B qt/build -G Ninja
    cmake --build qt/build

The result is one file, `qt/build/confluence-qt`: the QML, the texts and the
icons are inside it. Packages install it as `/usr/bin/confluence`. Its version
is the one in the root `Cargo.toml`, read by the first command: run it again
when that changes. `-DBUILD_TESTING=OFF` leaves the tests out.

On Debian:

- To build: `cmake ninja-build g++ pkg-config python3 qt6-base-dev
  qt6-declarative-dev qt6-svg-dev qt6-multimedia-dev libgstreamer1.0-dev
  libgstreamer-plugins-base1.0-dev`.
- To run, besides the libraries it is linked to: `qml6-module-qtquick
  qml6-module-qtquick-templates qml6-module-qtquick-dialogs
  qml6-module-qtqml-models qml6-module-qtqml-workerscript`, with
  `qt6-image-formats-plugins` for WebP and `qt6-svg-plugins` for SVG
  wallpapers. Videos and sound need a backend of Qt Multimedia with its
  decoders. Whether the connection is metered comes from a network information
  plugin of Qt Base; without one the daemon finds out by itself. The camera of a
  call is a GStreamer pipeline in the program, with `x264enc` or `openh264enc`,
  or an encoder of the hardware; those of a phone come through PipeWire, with
  `gstreamer1.0-pipewire`. So is the recording of a voice message, with `opusenc`
  and `oggmux` of the base plugins. Decoding what the other side of a call sends
  uses `gst-launch-1.0`:
  `gstreamer1.0-tools gstreamer1.0-plugins-base gstreamer1.0-plugins-good
  gstreamer1.0-plugins-bad gstreamer1.0-plugins-ugly gstreamer1.0-libav`.
  With `xdg-desktop-portal` the user chooses which application opens a file;
  without it the usual one does.

## How it is made

`src/` holds bridges, QObjects that QML sees as singletons of the module
`Confluence`: `App`, `T` (texts), `Theme`, `Motion`, `Accounts`, `Chats`,
`Chat`, `Gallery` (its pictures and videos while the viewer is open; the one on
show stays when its message goes), `Shared` (all that was sent in it, by
kinds), `Found` (what was looked for in it), `Targets` (where a message can be
forwarded to), `Outgoing` (files that are looked at before they are sent),
`Settings` (the ones the daemon keeps), `Preferences` (what the settings screen
shows of them), `Storage` (what the files take, and clearing them), `Library`,
`SignIn`, `Calls`, `Recorder` and `Player` (the only one there is: what plays
goes on whatever is on show).
`Chats` is the list as it is shown: the tab of a network, the toggles, the
account that narrows it down, or what is looked for. `Choice` and `Overview`, in
`Tabs`, are the rules of that, and the same as in the GTK interface. What the
user chooses there is remembered in the settings of the daemon; where the
program goes by itself, to show a chat that was opened from outside, is not.
`Everywhere` has the messages that a search over the list finds in every
account, the newest first. `ChatActs` does what the menu of a chat says, and
`NewChat`, with the contacts in its `people`, begins a conversation or makes a
group. `ChatLine` is what the row of a chat says, and `Fold` how a search
compares: capitals and accents do not count.
`Link` is the only one that talks to the daemon and connects again when it goes
away. `Link::away` says that it has been gone for too long, or never stays long
enough to give the lists. A daemon from before this version that lacks something
needed is asked to leave, once and never during a call, and the new one is
started: `Starter` does that with the systemd unit when the program is
installed, or else runs the one beside it. `Transfers` knows what is being downloaded, and `Media` says how a
file is shown because of it. `Film` draws a video. `Paging` is the arithmetic
of older messages: where a row goes, which page is asked for next and, in
`Hunt`, how far back a message is looked for. `Head` is the line under the name
of a conversation, `Places` where its new messages begin and what it says when
it has none to show, `Swipe` when a finger pulls a message to answer it, and
`Drafts` the file with what waits to be sent. `Messages` says a message in
words, `MessageMenu` what can be done with it and `OneFile` what may leave with
it. `EmojiView` is the list of `emoji.txt`, by groups or by what the user looks
for. `Track` is a voice message or an audio file to play, and
`Queue` the voice messages that follow it. `SeekLine` draws the bars or the line
of one, and moves the position. `Hold` is what a finger on the button that
records asks for, in plain functions: sending, giving up, or going on without
it. `Microphone` is the pipeline of the recording, which rests and goes on in the
same file; that one can be read while it is written, so `Player` plays what was
recorded so far. `EnterKey` says what the Enter key does in the entry.
`Activation` is the program on the session bus: one instance,
`--gapplication-service`, `--chat ACCOUNT CHAT`, and the actions of the
application, among them `settings`, `settings-page` with the id of a page and
`stickers`. Without a bus it runs as a plain window. `Mpris` shows the
player to the system as `org.mpris.MediaPlayer2.confluence` while something is
loaded, for the media keys and the lock screen. `Background` hides the window
instead of closing it while something plays, and ends the program after it;
paused, it waits ten minutes.

`Library` holds the stickers, the packs and their folders, as the daemon last
told them, and asks for what is done to them. They are read when the first
screen shows them, and again only while one does. `Shelf` has the rules in plain
functions, with no window: the sections of each grouping, what the mark of a
network says and does, what a menu offers, which packs are downloaded for a
view, and the sentence of the sync. `StickerView` lays that out for the panel
and for the manager, the same way for both: it says where each heading and each
sticker is, and only those near what is in sight are made (`StickerShelf.qml`).
Its lists are `Rows`, which tell what came, went, moved or changed by their
keys, so that nothing is made anew without need.

`SignIn` is an account on its way: how it was begun, the step the daemon is at
and the words for it. `Steps` has the rules in plain functions: the steps of each
way to link an account and which one the user is at, what a question asks for, a
code that is sent as soon as it is whole, and how long one is still good.
`PhoneNumber` is what one looks like while it is written. A dialog that is closed
gives the account up; until then what was typed, but for a password, is there for
a user who comes back to a page. One under way ends with the daemon, which is said
like any other failure.

`Explain` says what did not work and why (`explain(error, action)`), only why for
a page that says the rest itself (`why(error)`), and whether to ask for it once
more is of use. `Shell::tell` shows it as a note, with a button for that where
there is one more try in it. `WindowFile` keeps the size of the window in
`~/.local/state/confluence/window-qt.json`, and `Hover` says where the small bar
over the messages goes.

`Calls` is the call on screen, `CallState` its rules in plain functions: how
long it still says why it ended, and when it can be placed again. One that comes
during another waits for its turn and is not declined. Its screen can be left,
and then `CallBar.qml` is there. `Speaker` asks the service that moves the sound
of a phone, `org.mobian_project.CallAudio`, where there is one. `Cameras` lists
the cameras and says which one is used, by plain functions as well: the one
chosen in the settings, or the last one; a tap goes to the other side. `Sight`
does that for a call, with the turns of each camera, and `Capture` has the
pipeline: opening, changing and closing a camera happen on a thread of its own.
`VideoLink` takes its pictures to the daemon and brings those of the other side.
The names of the cameras in the settings are the same in the GTK interface. A
camera is open only while its call is on screen.

`qml/` holds the screens, drawn over `QtQuick.Templates` with the colours of
`Theme`. `Ui` lets any screen ask for a question, a menu or a file. File
dialogs are the desktop's own where there are any. What covers the window tells
it (`Ui.cover`), so that a short note is shown over what the user looks at.
`Acts` does what the entries of the menu of a message say, in the conversation
and in the viewer, and `ChatMenu` is the one of a chat in the list. `EmptyState`
is what a page with nothing in it shows, and `EmptyPage` such a page where there
may be little room; `Greeting` is a conversation with nothing yet. `Welcome` is
what the whole window shows while there is no account. `AddAccount` has the pages
of each network, and `LinkProgress` the steps of the way. A dialog that is `snug`
is only as high as what is in it, and lies at the foot of a narrow window.
`HoverBar` is beside the bubble under the pointer, and `Shortcuts` is the list of
the keys.
`ListRow`
is what a chat, an archived one and a message that was found have in common.
`RecordRow` takes the place of the entry in `Composer` while something is
recorded. `ChatGround` is what lies behind messages, and `LookPreview` a few of
them, which show the look while it is chosen.
`EmojiGrid` is any emoji, to put anywhere. `SharedMedia` and
`ChatSearch` take the place of the messages in `ChatPage` (`over`). `Aside` puts
`DetailsPage`, the page about a chat, where there is room for it: beside the
conversation from 1200 px on, in a dialog over it in a window with two columns,
and in the place of the messages on a phone. `PersonRow` and `PeopleChips` choose
people, `EditableLine` changes a text where it stands and `CopyText` is one that
can be marked.

- **Texts** come from the table in `crates/confluence-app/src/i18n.rs`, read by
  `tools/texts.py` during the build. What only this interface says is in
  `texts.json`; a text in both is taken from the first, with a warning. The
  build ends with an error when a text has no translation. One that is not
  written where it is looked up is marked with `QT_TR_NOOP`. Texts with a
  number take one wording for one and another for the rest: `T.count` in QML,
  `textCount` in C++. What the daemon says goes through `daemonText`, and an error
  through `explain`, with the sentence for what was not done, so errors stay in
  English until then, those of `Link` too.
- **Networks** are in the table of `Networks.cpp`: names, colours and order, and
  what a bridge calls each. It is a copy of the one in
  `crates/confluence-core/src/network.rs`; `tools/networks.py` compares them
  during the build, which ends with an error when they differ. A chat counts as
  the network its people are on (`networks::of`), whatever account it comes
  through.
- **Tabs** (`NetworkTabs`) are at the foot of a narrow window and on top of the
  list of a wide one, and are not there with one network. `ChatListPage.ground`
  is what they leave free, for the short notes. A toggle that is on stays in
  sight at the end of the line (`TabLine.kept`), as it hides chats.
- **Two columns**: the list takes 32 % of a wide window, from 300 to 420 px, and
  the messages are at most 860 px wide in the rest.
- **Keys** are `Shortcut`s of `Main.qml`. Those about the chats wait while
  something is over the list (`listed`). Whoever adds one adds it to
  `Shortcuts.qml`.
- **The archive** is a page of the list, behind its first row, which is there
  while something is archived and nothing is looked for. A search looks in the
  archive and in every network, whatever the tab.
- **The list says what it knows** in `Chats.state`: until the daemon has told
  what there is, nobody is told that there are no accounts.
- **Icons** are the ones in `icons/` and `data/icons`, painted in the colour of
  the text.
- **Appearance** is `~/.config/confluence/appearance.json`, shared with the GTK
  interface; a change made by one shows in the other at once. On Plasma the
  default accent is the highlight of the colour scheme. `Presets` has the
  ready-made themes, each with colours for a light and for a dark window: the
  file keeps the name (`preset`) and the colours as they were chosen, and
  `presets::worn` says what they are now. Picking one colour leaves the theme.
  "Solid" has the accent itself for the bubbles of the user. A file is looked at
  for the theme its colours are of (`presets::settled`) only when its name or its
  colours changed: the system may have another accent by then. `Shades` is the
  arithmetic of colours: what reads on what, a text that is a little faint, and
  the two of the ticks.
- **Behind the messages** is a little of the accent, unless the user chose a
  colour or a picture, with a pattern over it (`pattern`: `dots`, `doodles` or
  `none`). `Backdrop` draws one small tile of it, which an `Image` repeats: it is
  drawn once and stays where it is while the messages move. The numbers and the
  drawings are those of the GTK interface.
- **Motion** decides whether things move: the user's choice in Appearance or
  else the system's (the settings portal, the speed of animations of Plasma
  and, from Qt 6.12, its accessibility hints). What is animated is the opacity,
  the scale and a `Translate` of plain items: `Fade`, `Pop` (a number or a mark
  that is new), `Sign` (an icon that becomes another one), `Arrival` (a bubble
  that comes in) and `Blend` (a picture that takes the place of its preview)
  run when they are told to, over what is there already.
- **A message that arrives** is told by `Chat.arrived`, for up to three that
  came at the end in front of the user (`Arrivals.h`): never for what is loaded,
  nor for the row of one that was sent and got its id. A daemon without
  `replaces` tells of that one as of a message that is gone and another one: the
  row waits a moment for it (`Conversation::pendingOf`). The list glides there by
  how far it is from its end (`behind` in `ChatPage`), a page at the most, and
  the user stops it by moving it. The bubble of whoever writes is in the header
  of the list, which is under the newest message.
- **Voice messages** go on evenly between two reports of the player
  (`Playhead.h`), only the one that plays, and with a new picture for each half
  pixel at the most. While one is recorded there is a bar for each tenth of a
  second (`Recorder.step`).
- **Animated stickers** are read with the WebP plugin of Qt, by `Reel`: once for
  all the copies that play, on another thread, with pictures of 192 pixels and
  thirty a second at the most, and at their own speed. `Picture` plays them
  always, three times after a tap, or never, as `Motion.media` says, and `Cast`
  chooses which do: three at once, the newest of those whose middle is in sight,
  and always the one that the user opened, and none while the window is not
  visible. The others have only their first picture. It looks again when the list
  moves or changes, and not by the clock. An animated picture that is no sticker
  plays as its file says (`AnimatedImage`).
- **Stickers** are grouped as `stickers.grouping` says, in the panel and in the
  manager alike. A pack that is not here has its places in grey and is
  downloaded once it is less than a window away, two at a time; one that fails
  waits for the user. What has happened above does not move what is in sight.
  A daemon without `packs` has neither the choice nor the marks, and the
  stickers lie by the name of their pack. The heading on top is that of what is
  under it; the tab is that of the section gone to, also when it is too near the
  end to get there. Whether the sync copies or removes, and how many the user
  asked for, is what the daemon says: nothing of it is guessed.
- **Menus** have only what can be done: an entry is there when the daemon has
  the request (`Link::has`), the account can do it (`features` of the account)
  and the message allows it. The one of a message is at the foot of a narrow
  window, and the message moves up to stay in sight. What is picked is done
  when the menu has gone, so that it can take the keyboard, and to the message
  as it is by then.
- **The menu of a chat** goes by `caps`, of the chat or else of its account:
  `chatmenu::entries` says which entries there are and `chatmenu::question` what
  is asked before something is lost, with Cancel as the answer at hand. Taking it
  away from the other side as well is a tick, which is off at first. A chat that
  is emptied can be removed and back at once (`ChatList::emptied`): what the user
  has written or recorded there goes only when the chat is `gone`.
- **The menu of a conversation** is `chatmenu::ofOpen`; what mutes it is the
  entry of the menu of its row.
- **The line under the name** (`Chat.detail`) says the first of these there is:
  who is writing or recording, that nothing goes in or out, or who is there and
  through which network and account. It is always as high as its letters, so
  that nothing moves. `chat_details` is asked for when the conversation opens
  and when the page about it does, and never by a clock.
- **The page about a chat** (`ChatInfo`) has the parts that
  `details::sections` says, in its order, and `DetailsPage` has one item for
  each. What is not known of a chat or cannot be done in it is not there. A name
  or a topic that was written stays while the daemon is asked, and what there was
  comes back when it refuses. What can be done with a member is
  `members::acts`; what loses something, at the end of the page, are entries of
  the menu of the chat with the same questions. Nothing changes before the daemon
  says so.
- **People are added** to a group in `Adding`, from the contacts who are not in
  it. Those who only take an invitation are listed after it, each with a button
  that sends one, and what the network refused is told with its reason.
- **A group that was left** keeps its messages, with a line in the place of the
  entry. What sends something asks `Chat.writes`, and the entry is disabled as
  well: one that is only out of sight keeps the keyboard.
- **Who sent what**: the messages of one person in a row, with less than five
  minutes from one to the next and within one day, belong together.
  `senders::placeOf` says which place a bubble has among them (`place` of a
  message: `single`, `first`, `middle`, `last`); an album is one bubble. In a
  group the face of the sender is beside the last one, and comes from the
  members that `chat_details` tells of, or is their letters. `senders::colorOf`
  gives everybody one of eight colours by their id, and `Theme.senderColor` what
  of it can be read on a bubble. It is that of the GTK interface. The line
  that says where the new ones begin parts them as well.
- **Those that belong together** are 2 px from one another and 8 px from the
  others. The first one has the name, and the last one the time and what became
  of it, in the last line of its words where there is room; another one says what
  became of it only if that is something else (`odd` of a message,
  `senders::shows`). With `time_always` each has its own. `Theme.corners` says
  how round each corner is and `Theme.within` those of a picture inside; with
  `tails` as `drawn` the last one has a `Tail` outside of it, which takes no
  room.
- **How far a message got** is a `Delivery`: a clock, a tick, two, two in another
  colour once it was read, or a warning, with their names for a screen reader.
- **The day** is told of the shorter the nearer it is (`messages::dayText`), and
  anew when another one begins (`Conversation::refreshDays`). While the user
  scrolls, the one of the message at the top stands over the messages.
- **An album** has the words of all of it at its end. When several of its parts
  have some, each file has its own under it (`album::captions`). A tap on one of
  its reactions is about the part that has it (`album::reacted`, and `of` in the
  reactions of a message).
- **Links** of a text are found by `links::find`, which leaves out what the
  sentence puts after them. The tab for them on the page of what was shared has
  one row for each message. `Written` shows a text with its links to be tapped:
  `links::markup` escapes all the rest. Only `http` and `https` open, and once
  by two taps.
- **What a link leads to** is shown under a message when the user wants that
  (`privacy.link_previews`, off at first, as the site learns of it). The list
  says which messages are on screen once it rests (`Chat.seen`), and `Previews`
  has the daemon asked for the first link of each text, once while the program
  runs. What is known stays on screen while there is no daemon. A tap opens what
  was written, whatever the page says of itself.
- **What waits to be sent** in each chat is its text, the message it answers,
  the one that was being changed and the recording. It is in
  `~/.local/state/confluence/drafts-qt.json`, which only the user can read,
  written a second after the last change, when the chat is left and when the
  program ends; the row of the chat says so. What waits in a chat that is gone
  goes with it, half a second after the list came without it: it may have got
  another id, which is told later. A message that is answered and is not there
  any more takes the line over the entry with it, and the text stays. The GTK
  interface has a file of its own.
- **What is new** is counted from the end with the `unread` of the chat, read
  before the daemon is told that it was seen (`Shell::setChatShown`). The
  conversation opens where it begins. When it turns out to begin further back,
  as only the network had the rest, the view goes there unless the user has
  scrolled by then (`newsMoved`).
- **The end** of the messages is in sight from 80 px on (`near`): from there what
  arrives is followed, and from anywhere else there is a button that goes back
  and counts it. Whatever moves the view says which of the two it is.
- **What a conversation says** (`Chat.says`) is over its messages, or in their
  place: that it loads, after a fifth of a second, that it could not, with a way
  to try again, or that there is nothing yet. No note says so besides, unless it
  was the newest messages that did not come after a new connection: then they
  are what is asked for again. One with nothing on screen asks for older
  messages twice at most: what was cleared on this device only would be asked
  for without end.
- **To answer** a message, a finger pulls it to the right and a mouse clicks it
  twice. Which way the finger goes is decided once, so that the list, the
  position of a voice message and a photo keep theirs.
- **What is sent** has a row at once, with an id that starts with `local-`; the
  message that comes back says in `replaces` which row it is. Whatever keeps an
  id (the reply, the text being changed, the viewer, the player) follows it.
  One that failed keeps its reason and is sent again in its place.
- **A quote and a result of the search** go to a message through `Chat.reach`,
  which asks for older pages, twenty at most.
- **Files to send** are looked at first, however they come: chosen, pasted or
  dropped. What the daemon does not take is offered again, with its words. A
  text that is dropped goes to the entry.
- **Files that are kept** start in the folder for downloads, in the dialog that
  asks where.
- **Files** of messages are the daemon's: it alone decides what is fetched,
  keeps it and deletes it. This interface asks for one when it is tapped or its
  page of the viewer is shown, says that it is in use when it is opened, and
  never writes or removes any by itself. `Chat` has the state of each as `fileState`:
  here, waiting, downloading, remote, failed or gone.
- **Settings** of the daemon are read with `Settings.values` and changed one at
  a time with `Settings.set("storage.images_days", 30)`. The control shows what
  is in `values`, which comes back when the daemon refuses a change. They are
  asked for again (`Settings.ask`) whenever their screen opens, because only
  then does the daemon look for a converter that was installed since.
- **The settings screen** (`SettingsDialog`) is an index and seven pages:
  `general`, `notifications`, `media`, `storage`, `privacy`, `appearance` and
  `accounts`. In a wide window the index stays at the side. Which pages and rows
  there are is said by one function without a window, `pages::sheet`, from what
  the daemon can do, the settings and the accounts; it follows the same rules as
  the one of the GTK interface. A row that is a setting goes by the name of the
  setting. What the daemon or the networks cannot do is not there; what waits
  for another row is greyed, and its line says for which. `Preferences.rows`
  has the ones there are, and `SwitchRow` and `PickRow` need only the `setting`
  and a title. A value that deletes files at once is asked about first
  (`choices::question`). With a daemon that has no settings every page but
  Appearance offers to restart it, while there is no call.
  `CONFLUENCE_SHOW_ALL_ROWS=1` shows also the rows that need an account of
  another network.
- **Accounts** are a page of it. `Lamp` gives the colour and the few words for
  how one is doing, and for each network behind it.
- **Playing**: a voice message that came in is reported as listened to once,
  when it sounds. The ones after it follow by themselves where the setting says
  so, and are fetched when they are not here. The speed is the one of the
  settings. A recording and a call pause it. From Qt 6.10 a faster voice keeps
  its pitch. While a finger holds the position (`Player.seek(part, true)`) the
  track does not end, so whoever says that says `Player.seek(part)` after it, or
  `Player.letGo()` when the finger is gone without having let go: `onCanceled`,
  and `Component.onDestruction`, as a touch is not cancelled when its item goes.
- **Recordings** are in `~/.cache/confluence/media/ACCOUNT/outgoing`, which
  only the user can read. One that is not sent waits in its conversation until
  it is sent or thrown away, also when the program ends. One under 700 ms is
  thrown away, and a note says so. One ends by itself after 30 minutes, not
  counting pauses, and when the microphone gives nothing for 8 seconds; what was
  heard until then waits. Without `opusenc` nothing is recorded, and a note says
  what is missing.

## Rules

- What can be tapped is at least 44 px. Nothing depends on hover or on a
  keyboard.
- One column under 700 px, two from there on. Text columns have a widest size.
- No polling and no animation at rest.
- How long a movement takes is `Motion.quick`, `Motion.normal` or
  `Motion.slow`, never a number: they are zero with motion off. One without an
  end runs only while `Motion.on`, and while what it stands for goes on.
- Something is what it will be at once, and moves after that: nothing waits for
  a movement to end. What follows a finger is exactly where that is.
- The rows of the list of chats and older messages do not move, nor does what is
  taken away.
- What the height of the messages depends on goes by whole points: the list goes
  to one each time it changes.
- A field takes the focus only when the user asked to write.
- The other button of a mouse is `OtherTap`: to a handler of its own for it,
  every tap of a finger is one as well.
- A button keeps the finger that is on it. What fills much of a bubble and has
  to leave it to those that hold, pull and scroll the message is an item with a
  `TapHandler` (`LinkCard`).
- `visible` of an item is false as well while something around it is out of
  sight. An item that takes its own from that of one inside it never comes back:
  it asks for what the other one shows (`text !== ""`).
- Text that comes from outside is always plain text (`Txt`), but for the links
  in a message (`Written`), and wraps or is cut: no message is wider than its
  place. The scene `media` of the screenshots checks it at 360 px.
- An accent that is written or drawn on a bubble is `Theme.mineAccent` or
  `Theme.theirsAccent`, and any other colour goes through `Theme.readable`:
  4.5 to 1 against what is under it, with any accent the user chooses. What is a
  little faint there is `Theme.mineDim` or `Theme.theirsDim`, never an opacity.
- What stands between the bubbles has a ground of its own: a picture or a
  pattern can be behind it. So has every line over and under a sticker (`Plate`
  in `Bubble.qml`), and its colours are those that read on `Theme.plate`.
- `visible` is false when that of a parent is: what decides about the parent
  must not read it from the child.
- A property never starts with `on` and a capital: QML takes it for a handler.
- No Qt function newer than 6.8 unless `QT_VERSION` guards it and 6.8 has its
  own way. No KDE Frameworks.
- Names, comments and log messages in English; the interface in Spanish and
  English.

## Tests

    ctest --test-dir qt/build --output-on-failure   # what needs no window
    python3 tests/qt_shots.py OUT_DIR               # screenshots of every screen
    python3 tests/qt_bus.py                         # single instance, activation, media keys

Each file of `qt/tests/` is one test. To add one, write `qt/tests/NAME.cpp`
with a class of Qt Test and end it with `CONFLUENCE_TEST(Class, "NAME")` and
`#include "NAME.moc"`; `ctest` runs it after the next build. All the sources
but `main.cpp` are at hand, and `Peer.h` is the other end of `Link` for what
depends on the answers of the daemon; `Programs.h` puts a script in the place
of a program, and leaves GStreamer without the plugins that look for devices.
The program that holds them,
`qt/build/confluence-qt-tests [NAME [FUNCTION]]`, is not installed.

All of them run off screen in a throwaway home, without the session bus, a
microphone, a camera or a sound card. The second drives the program with
`tests/qt_tour.qml`, which the variable `CONFLUENCE_QT_TOUR` loads;
`tests/qt_fake_daemon.py` stands in for the daemon where the demo account
falls short: files in every state, a daemon that fails, and an older one, which
stays (`older`) or gives way to the real one (`replaced`). The scene `tabs` has
accounts of many networks and then of one, `rows` goes over the rows of the
list, their menus, the search, the archive and the beginning of a conversation,
and in `absent` there is no daemon at
first. The scene `settings` goes through every page of the settings, changes
what is on them and looks at what the daemon was sent; in `limited` the daemon
has settings but neither the switches nor the storage, nor is there a camera,
and nothing can be done to a group.
`linking` begins without an account and links one in every way there is, which the
demo plays by itself with `CONFLUENCE_DEMO_LINKING=1`; in `signin` the stand-in
refuses numbers, codes and passwords, and there is a helper for WhatsApp for
Android that only writes down what it is told. `window` has the size of the
window, which is there again the next time, the keys, the bar under the pointer
and the note with `Try again`.
The scene `calls` has two cameras, calls that come and are placed, one during
another, and what they end with, `camera` has one camera, and the demo account
of `demo` sends back what three cameras gave. The scene `voice` has
voice messages in every state, the player and its bar, and `messages` has the
menu, what is sent, what does not leave and what is looked for. `writing` has
the place where one is written: what the Enter key does, emoji, a recording that
is held, given up, locked, paused and heard, and the page about the look.
`stickers` has the panel, the preview and the manager, with packs in every state
on every network; it checks that no word of them is cut at 360 px but the title
of a pack. In `limited` they are without packs. The
scene `conversation` goes from the header of one to its end with the demo account, and
the program is killed on the way to see what it finds again; `states` does the
same with networks and a daemon that go away. The scene `details` has the page
about a person, about a group that the user runs, about one where they are one
of its members and about a channel, at a third size too, where it is beside the
conversation. `bubbles` has all that is inside of one, with a finger as well as
with a mouse, and what is asked about links; `sends` has the link and the
messages that wait or did not leave of the demo account. `groups` shows a
conversation as a whole, in light and in dark: messages in a row from several
people, every ready-made theme, the patterns, the tails, the ticks and the days.
An error of QML in
the log makes a scene fail, and so does a camera that is no pattern.

The scenes `motion` and `playing` look at each step of what moves: the messages of
the demo account that are sent and arrive, and stickers, the viewer and a call
that rings. The first of them also measures that the program takes nothing of a
processor once all is still. With `--motion off` the pictures are of a program
that does not move, and each is taken twice, a moment after the last tap and at
its usual time: it fails if the two differ and it is not known why (`LATE` in
the script). `--motion both` does that with one beside it that moves, and at rest
they have to look the same.

Variables of the program that tests set:

- `CONFLUENCE_MICROPHONE`: the GStreamer element to record from.
- `CONFLUENCE_CAMERAS`: the cameras there are, instead of those of the system,
  as a JSON array of `{"id", "name", "facing", "source"}`, with `facing` as
  `front`, `back` or nothing and `source` a GStreamer element. `[]` is none.
  `CONFLUENCE_CAMERA`, the element of a single one, goes before it. With either
  the system is never asked for its cameras.
- `CONFLUENCE_AUDIO_SINK`: with any value, no sound device is opened to play.
- `CONFLUENCE_KEEP_SERVICE=1`: the daemon is neither started when it is not
  there nor replaced when it is an older one.
