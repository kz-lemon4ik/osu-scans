<p align="center">
  <img src="crates/osu-scans-gui/assets/lemon.svg" width="88" alt="">
</p>

<h1 align="center">osu!Scans</h1>

<p align="center">Your osu!stable and osu!lazer replays show what every rework did to your pp, when you got each milestone and which plays osu! lost.</p>

<p align="center">
  <a href="https://github.com/kz-lemon4ik/osu-scans/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/kz-lemon4ik/osu-scans?label=release&color=a28aea"></a>
  <a href="https://github.com/kz-lemon4ik/osu-scans/releases"><img alt="Downloads" src="https://img.shields.io/github/downloads/kz-lemon4ik/osu-scans/total?color=a28aea"></a>
  <a href="LICENSE"><img alt="License" src="https://img.shields.io/github/license/kz-lemon4ik/osu-scans?color=a28aea"></a>
  <a href="https://github.com/kz-lemon4ik/osu-scans/actions/workflows/ci.yml"><img alt="CI" src="https://img.shields.io/github/actions/workflow/status/kz-lemon4ik/osu-scans/ci.yml?branch=main&label=CI"></a>
  <a href="https://osu.scans.moe"><img alt="Website" src="https://img.shields.io/badge/website-osu.scans.moe-ff66aa"></a>
  <a href="https://osu.scans.moe/discord"><img alt="Discord" src="https://img.shields.io/badge/Discord-join-5865f2?logo=discord&logoColor=white"></a>
</p>

<p align="center">
  <a href="https://osu.scans.moe">Website</a> ·
  <a href="https://osu.scans.moe/download">Download</a> ·
  <a href="https://osu.scans.moe/rankings">Hall of Copium</a> ·
  <a href="https://osu.scans.moe/faq">FAQ</a> ·
  <a href="https://osu.scans.moe/discord">Discord</a> ·
  <a href="https://osu.scans.moe/privacy">Privacy</a> ·
  <a href="https://osu.scans.moe/terms">Terms</a>
</p>

<p align="center"><img src="docs/images/window.webp" width="900" alt="The window after a scan: the player card, the tiles of the program and the lost plays with the pp each one lost"></p>

Until October 2024 the osu!stable server kept one play per beatmap and mod combination: the one with the highest score. A new play with a higher score replaced the old one even when the old play was worth more pp, and a play that scored less than your record was not kept at all. That pp disappeared from your profile. Your local replays still have those plays, and this tool reads them back.

This is a Rust rewrite of the original Python desktop app.

## Download

Get the files from the [latest release](https://github.com/kz-lemon4ik/osu-scans/releases/latest).

- **Windows 10 and 11:** `osu-scans-<version>-windows-x64.exe`. It is one file and needs no installation: put it anywhere and run it. The settings, the keys, the scans and the map catalog are kept in `%APPDATA%\osu-scans`, the downloaded `.osu` files, covers and avatars in `%LOCALAPPDATA%\osu-scans`, so a newer version simply replaces the file. To remove the program, delete the file and these two folders.
- **Linux:** `osu-scans-<version>-linux-x64.tar.gz`, for distributions with glibc 2.35 or newer. Unpack it and run `./osu-scans-gui`, or run `./install.sh` to copy the programs into `~/.local/bin` and add the launcher entry and the icons.
- **macOS 11 or newer on Apple Silicon:** `osu-scans-<version>-macos-arm64.zip`. Unpack it and move osu!Scans to Applications. osu!stable runs on a Mac only through Wine, so pick its osu! folder with the folder button; the osu!lazer folder in `~/Library/Application Support/osu` is found by itself. In that dialog, Cmd+Shift+G opens a path you type or paste, and Cmd+Shift+. shows hidden folders such as `~/Library`, where Whisky and CrossOver keep their bottles.
- On Linux and macOS the settings and the keys are kept in `~/.config/osu-scans`, the scans and the map catalog in `~/.local/share/osu-scans`, the downloaded `.osu` files, covers and avatars in `~/.cache/osu-scans`.
- The command line `osu-scans` comes in the Linux archive and, for Windows and macOS, in `osu-scans-cli-<version>-windows-x64.zip` and `osu-scans-cli-<version>-macos-arm64.zip`. Open a terminal in the unpacked folder and run `.\osu-scans.exe` on Windows or `./osu-scans` elsewhere, or put the program on your PATH to type `osu-scans` as below.
- `SHA256SUMS` has the checksums of every file.

The program is not signed yet, so the first start needs one more step:

- **Windows:** SmartScreen may say "Windows protected your PC". Choose "More info", then "Run anyway". With Smart App Control turned on in Windows 11, an unsigned program cannot start at all and cannot be allowed one by one; that ends when the builds are signed.
- **macOS 15 and newer:** the system says it cannot verify osu!Scans. Choose Done, open System Settings, Privacy & Security, and choose "Open Anyway" next to osu!Scans. On macOS 14 and older, Control-click osu!Scans, choose Open, then Open again. For the command line, run `xattr -d com.apple.quarantine osu-scans` once.

For a regular scan, you need your replays from osu!stable, osu!lazer or both, and either your osu! account or the keys of your own osu! OAuth application. Logged in with osu!, the program asks the osu!Scans server, which shares one map cache and one queue between all players; with your own keys it asks the osu! API itself. A regular scan only reads your game files. Restore asks for confirmation before installing maps or importing scores.

## Window

The window runs the same scan as the command line. "Log in with osu!" opens osu!'s login in the browser once you tick "I agree to the Terms and Privacy policy": the scans you make, their pictures and the replays of their lost plays become public on the osu!Scans site. After it, the scan goes through the osu!Scans server under your account, and a wait in its queue counts down in the status line. While the window waits for the browser you can open it again or cancel. When a login expires, the window says so and returns to the login. "Use your own API keys" saves the keys of your own osu! OAuth application instead; the sheet lists the steps, and the keys are checked before they are saved. With your own keys the player name comes from the osu! config, and the pen next to the name lets you type another name, an ID or a profile link in its place; a player that is not found leaves the name as it was. The door next to the name logs out and deletes the saved login and keys, so you can switch between your account and your own keys. The card only shows the numbers of the player it names.

- Which osu! you play is asked once, when both folders are found: osu!stable, osu!lazer or both, with the official logo of each. The switch above the folders changes it later, and each folder has its own line and button. The folders are found the same way as in the command line and remembered.
- The player card sums you up the way the badge picture and the site do: the pp your plays earned and the pp from reworks, which add up to your pp now, and, after a line, the pp your Loved plays would add (pp with Loved) and the pp your lost plays would add (pp lost), each with a hint on hover; before the first scan it shows your rank and pp. Pictures on the card opens the share pictures of the shown scan, and My page opens your page on the osu!Scans site.
- Under it, a tile for each part of the program: Milestones, Unranked PP, Lost scores and Restore. A click opens a tile, next to the tiles in a wide window or over them in a narrow one.
- Start scan becomes Cancel scan during a scan. The status tells the step, and in red what stopped it, with Details for the log. Every finished scan is kept in the scan history, and any panel opens an earlier one.
- A finished scan opens Milestones. Lost scores shows Lost plays, numbered and ordered by pp or by the pp they lost, and Potential Top. A row shows the status of its map with the same icon as the site, its mods, the accuracy and the pp; hover the pp to see what osu! kept or how much the play weighs. A click on a row opens the whole score, with Open on osu! and Copy; a right click copies it as text. A click on a column header sorts by it and a second click reverses the order. The magnifier, or Ctrl+F, opens a search that keeps only the plays whose title, artist, difficulty, mapper, mods or date match. The date button lists your scans and opens the folder of the shown scan.
- Logged in with osu!, every finished scan of your own goes up by itself: it is published in the Hall of Copium, the replays of the lost plays in your Potential Top are sent so other players can watch them, and its pictures go to your page. A play whose replay went out is marked replay, one still waiting replay uploading; waiting replays go out when the window shows the scan again. Next to the date, a dot and a word tell whether the shown scan is private, checking, verified or hidden. Scans you made before you agreed stay private. To have your data deleted, write to the address in the privacy policy. The server takes five new scans an hour from each account. With your own keys nothing is sent: a scan belongs to an osu! account.
- Players who logged in before see the new terms once and either agree or log out; until then nothing is sent.
- The window opens 1440 by 820, or as large as the screen allows, and comes back at the size it was left. From 1300 px wide the controls and the results sit side by side; in a narrower window Milestones opens over the controls when a scan ends, a tile opens its view, and Back returns to the controls.
- Every button works from the keyboard: Tab moves, Space or Enter presses. Esc closes the top layer: a menu, a sheet, the search, then the results.
- Once a day the window looks for a new release. A newer release signed by the author is downloaded, checked against its checksum and put in place of the program, which runs it from the next start; the log says so. A copy built from source does not update itself, and Check for updates in About names the new version and opens its page.
- The text of the log can be selected and copied. The log is also written to `log.txt` in the program's data folder (`%APPDATA%\osu-scans` on Windows, `~/.local/share/osu-scans` elsewhere); when it grows past 1 MiB it moves to `log.old.txt` at the next start.
- The settings are shared with the command line. Clear cache, in About, removes the downloaded avatars and covers and keeps the scan history, the map catalog and the settings.

On Linux the launcher entry and the icons come from `install.sh`. It copies `moe.scans.OsuScans.desktop` and the lemon icons into `$XDG_DATA_HOME` (`~/.local/share` by default). Under Wayland the window takes its icon from this entry, which has the same app id as the window. On Windows the icon is built into the executable.

## Share images

After every scan the window saves these pictures into the scan's folder (Lost scores and Potential Top only when osu! lost some of your plays):

- `summary_badge.png`: the player summary, as on the player card: pp earned, pp from reworks, Unranked PP and lost pp;
- `lost_scores.png`: your lost plays on ranked maps, or on all maps when the scan included unranked and loved ones;
- `potential_top.png`: your top 200 as it would be with the lost plays kept, with the pp and accuracy it would give;
- `unranked_top.png` (Unranked PP): your top as it would be with the Loved, unranked and practice plays you tick, with the pp and accuracy it would give and those plays with their places;
- `milestones.png` (Plays), when the scan has a pp history: your pp over time and a row for each 100 pp milestone. A row starts with the play that first got the milestone, goes on with every play that got it again after a rework took it, and ends with the first play worth it by today's formula, or a note that nothing holds it today. Each play shows its pp by the formula of that day and today's, with today's in red when it is worth less than the milestone now, and an approximate sign when the formula of that day is an estimate. A play deleted by osu!, taken from the osu! profile or beaten earlier on a map that was not ranked yet says so under its pp, and a mark in its corner tells more: a weight for an overweighted map, a feather for the first play without one, a dashed circle for an unranked map, and a heart for a Loved one. Next to osu!lazer plays, osu!stable plays carry the Classic mod among their mods, the way osu! itself shows them. Above the rows: the year you started, your pp now, your peak and what the reworks did in total. The legend stands above the rows, a tag next to the date says again or today, and milestones in a row that the same plays hold share one row, like 600–900.
- `milestones_account.png` (Account), with the same history: your 1k, 2k… total pp milestones, each with the moment you reached it by the formula of that day and by today's;
- `milestones_stars.png` (Stars), when the scan has star milestones: your first pass, full combo and perfect play at each star rating.

<p align="center">
  <img src="docs/images/summary-badge.webp" width="520" alt="The badge picture: pp earned, pp from reworks, Unranked PP and lost pp"><br>
  <img src="docs/images/potential-top.webp" width="700" alt="The Potential Top picture: the top plays with the lost ones kept">
</p>

"Plays on pictures", next to the pictures, sets how many plays the Lost scores and Potential Top pictures list, from 1 to 100; a new number draws the pictures again. Pictures drawn by an earlier version are drawn again when their scan is opened. The pictures are drawn at twice their size from images prepared at exactly that size, so they stay sharp when a chat shows them in full.

Pictures, on the player card, shows every picture of the shown scan one under the other, under the headings Summary, Milestones and Lost scores. A click on a picture opens it in your image viewer, and a right click offers Copy image and Open. The arrows above them jump to the previous or the next picture.

The pictures of every new scan go to your page on the osu!Scans site by themselves, where each one can be opened, downloaded or linked on its own. Copy link copies the link to that page; for a scan whose pictures are not there yet, such as one made before you agreed, it uploads them first, and when the link cannot be copied the page opens in the browser. While pictures upload, the button counts them, and after a failure its tooltip shows why. A scan made before the images existed has none, and Draw pictures makes them.

Shared pictures are public: the address of their page holds your osu! user id, so anyone can find them. The window sends them as lossless WebP, the site keeps only your newest picture of each kind, and Remove my pictures on their page deletes them.

Restore, Milestones and score details share artwork. They reuse cached images, look for a background in the installed map, then request a 400×140 card from assets.ppy.sh if needed. Wide rows in exported PNGs can use a 900×250 cover. Small milestone images use the card. If the wide image is unavailable, the export can reuse a cached card.

For maps imported into lazer through Restore, the app remembers the background file hash from the archive so it can find the image in the lazer store. Older installations without that mapping use cached or online artwork. Clear cache removes the images and these references.

## Milestones

After a scan the window rates every play you have a replay of, and the plays of your online top 200 whose replays are gone (deleted or set on another computer), with every pp system since 2014. Milestones has three views, like the profile on the site.

- Plays: your pp over time, with the plays a month from your osu! profile under it on the same scale, and a lane for each 100 pp milestone: the play that first got it, every play that got it again after a rework took it, and the first play worth it by today's formula, or not held today.
- Account: your 1k, 2k… total pp milestones and the moment you reached each by the formula of that day and by today's. Below it, every pp system since 2014: the change it made to your pp on its day and what all your plays would be worth by it today. A system from before your first play shows what it does to your plays of today against the system before it. Values for 2014 and early 2015 are estimates, under their own line and marked with ≈.
- Stars: your first pass, full combo and perfect play at each star rating, by the formula of that day and by today's. As osu! medals counts plays the way osu! gives its pass and full combo medals: no Easy, No Fail or Half Time, and osu!lazer plays only from 11 March 2024, when lazer began to give medals; with With Loved and With Unranked off, the first play at each star rating is the one that got the medal (the full combo medal is Perfect here). By default every pass counts, osu!lazer plays from before then too. The choice is kept, and the picture follows it.

A dot on the chart shows its map, and a click opens it on osu!. A play known only from the online top says from the osu! profile and fills only the highest milestone it reaches, a first that osu! deleted later says deleted by osu!, and a weight in the corner marks a play on a map that broke a pp system for a while. Plays set before their map was ranked never counted and are left out; the next first names the earlier one. Replays of other servers, whose score numbers are far below osu!'s, are left out everywhere. Hover a rework to see the three maps it moved most. The history is saved with the scan, so an earlier scan opens without counting again. When the folder has no replays of the player, or only a few saved ones, the window says so and shows no milestones, peak or reworks. When replays of a part of the months you played are missing (more than 5% of your plays), it says where the replays start, calls the plays the earliest here instead of the first, and marks the peak and the reworks as estimates with ≈.

## osu!lazer

The program reads the osu!lazer data folder next to the osu! one: `%APPDATA%\osu` on Windows, `~/.local/share/osu` on Linux (or the Flatpak folder), `~/Library/Application Support/osu` on macOS, and the folder lazer moved its files to when `storage.ini` says so. `--lazer-dir` points at another one. `--client stable`, `--client lazer` or `--client both` chooses which osu! you play, and the choice is remembered (`--no-lazer` is the same as `--client stable` for one run); by default both are read. The lazer folder alone is enough, and the player name then comes from lazer's settings.

- Local scans and Restore follow [osu!standard mod status](https://osu.ppy.sh/wiki/en/Gameplay/Game_modifier_%28lazer%29). Traceable and Blinds can count towards ranked milestones. Difficulty Adjust, custom speeds and Classic played in lazer cannot. The Classic label added to a stable score does not change its eligibility.
- Double Time and Nightcore use 1.50×, Half Time and Daycore use 0.75×. Changing pitch alone on Double Time or Half Time preserves eligibility. Easy, Hidden and Flashlight require default settings. A default value written explicitly counts the same as an omitted one.
- osu! never dropped a lazer play, so lazer plays are never lost and never push a stable play out; a stable play that a better lazer play on the same map beats is not lost either.
- Lazer plays gave pp from 30 January 2024. An older lazer play still gives no pp on osu!: it shows its pp by today's formula dimmed, the way lazer shows plays that give no pp, its milestone card has a dash for the pp of that day, and it stays out of your pp totals.
- Plays are marked the way osu! marks them: where a list holds plays of both clients, osu!stable plays carry the Classic mod (CL), as on the osu! site in Lazer mode; lazer plays carry no extra mark. The Plays chart draws a thin line in osu! pink at your first osu!lazer play, and the stat under it says you play mostly on osu!lazer since the month from which your lazer plays never fell behind your stable ones; a player with lazer plays only has no such month.
- Stable replays that lazer copied when it imported stable are counted once, and a lazer play is the player's by the account it was set on, whatever name it carries.
- When several lazer folders are found, the one lazer used last is read. When none of the replays are under the player's name, the scan says so and asks for the name with `--player`.

## Unranked PP

Unranked PP counts your best play on every map that gives no pp, rated by today's formula: Loved maps; Unranked, the graveyard, pending, WIP and unknown ones; and Practice, maps that are not on osu! at all, like a part of a map saved as a difficulty of its own. Its Potential Top tab builds your top from the plays you pick: Ranked, your online top; Lost, the lost plays on ranked maps; and Loved, Unranked and Practice. It starts with Ranked and Loved, the footer gives your pp with those plays, the gain, the accuracy and how many plays are new in the top, and the Potential Top tab of Lost scores is the same table, started with Ranked and Lost. The All plays tab lists every such play, best first, with the same switches for its three kinds. The switches sit in one row and the question mark next to Practice tells what counts as practice. The status column shows the kinds these switches count: chevrons for ranked and qualified maps, a heart for Loved, a dashed circle for every unranked map and a dumbbell for practice, with the exact status on hover. The player card and the badge picture add what your Loved plays would give, counted the way this top starts.

If a signed-in scan fails, **Send report** sends the app version, operating system, last few scan stages and error category to the private admin log. It leaves out your username, file paths and raw log. The button is optional. No report is sent automatically.

## Restore maps and plays

Sign in and open **Restore**, even with an empty osu! folder. No local scan is required. Compare the two time estimates, choose **Scores & maps** or **Maps only** and press **Start restore** beside them. **Start scan** runs the ordinary scan without a Restore search. The app checks your Most Played list and, if requested, looks up the scores osu! still retains on eligible osu!standard difficulties. The first time estimate uses the profile’s Most Played count. It assumes one player and, for scores, a lookup on every difficulty. Once the list is known, the app uses the remaining eligible maps and the shared capacity. Local checks, queue waits and daily limits can extend the search. Large histories can span days. Attempts can identify a missing map even when no score survives.

**Missing scores** shows plays that have no matching replay on your computer. The list updates after the local check. The highest pp comes first, with more recent plays first for a tie. The app uses pp from osu! when available, then a local calculation for supported plays with a matching map. Scores with no pp appear last, grouped by title and difficulty. Click a heading to change the sort order. Click a score for its accuracy, combo, hit counts, mods and map. When a saved lazer score has no accuracy field, the app can recover its accuracy from the hit results and the maximum counts, including slider ticks and tails. **Show set** highlights its missing set without selecting it.

**Missing maps** lists sets you can download. Switch between the two lists without interrupting the task. **Ctrl+F** searches the current list. Each list keeps its own search and scroll position.

**Pause restore** saves your place. **Resume restore** continues the search. After completion, **Check again** opens the two choices without starting a search. Press **Start restore** to check for changes in play counts. Opening Restore shows the last saved comparison for your account and selected folders. **Recheck folder** compares your local files with the saved scores. Only **Start restore** or **Resume restore** starts the online search. Ordinary scans have priority and active players share turns. Time estimates exclude pauses and daily resets. After reaching the daily limit, resume after 00:00 UTC. Personal API keys still support local scans and map recovery from replays. Online score recovery requires signing in with osu!.

Stored scores are available offline. The missing map list waits for scrolling to stop for 300 ms before requesting artwork for visible rows. Restore, Milestones and score details share a 32 MiB disk cache for card images. Oldest cards are removed first. Large covers for exports have a separate cache. Missing artwork leaves the row plain. The offline preview uses cached artwork only.

After a successful search, the app starts a regular scan and publishes it under the same rules as **Start scan**. Restore stays open with the scan result. A green dot marks sections with results to review. If the score search adds rated plays, the scan includes a separate reconstructed history. These added scores do not contribute to public rankings. Opening an archive, pausing and rechecking folders do not trigger publication.

Use the **Milestones** tile to see both histories. In a compact window, use Back to reach the tiles. Choose **Scan** or **Restored** to switch sources when both are available. The restored view shows the earliest known play for each pp threshold. Gaps can make a date appear later than it was. Switching sources leaves the saved scan, its pictures and the Hall unchanged.

In osu!stable, Restore also lists sets missing from Songs that it can identify from your replays. Choose **Local maps** to look up unknown maps from replays, or **Find maps** when using personal keys. The combined Restore list starts unchecked. Click a row to select it or choose **Select all**. When searching, **Select shown** applies to the matching rows only. The arrow opens the set on osu!. Choose **Install maps in osu!stable** or **Install maps in osu!lazer** and confirm the selection and destination. In stable or Both mode, Restore unpacks selected sets from mirrors into new folders in Songs. In lazer mode, choose the osu!lazer application to open the downloaded sets and use **Recheck folder** once the client finishes importing. **Stop downloads** lets active transfers finish and keeps the remaining sets selected. The queue also stops after three consecutive transfer or extraction failures. Press F5 in osu!stable song select to refresh the map list. Choose **Recheck folder** to update your local comparison after installing maps. Existing files are left untouched. A mirror might not have the same version you played.

Adding scores to the game is optional. Choose **Add scores to osu!stable** or **Add scores to osu!lazer**. Select a single client and review the count before confirming. Import includes all compatible classic scores, even when the list is filtered. A score needs an online stable ID, classic points and an installed map that matches the saved result. Native lazer plays stay in the app. No cursor movement or key presses are recovered.

- **osu!stable**. Close the game first. The app checks for duplicates, backs up an existing scores.db as scores.db.*.bak beside the original, then replaces scores.db. It leaves Data/r alone. Check Local Ranking after restarting. Rebuilding the database can remove these entries. To revert, close the game, keep a copy of the newer file and restore the backup as scores.db. That restores the entire database to the time of the backup.
- **osu!lazer**. Choose the application to open the score files. Each .osr contains a header without replay frames. Points and grades may change when converted. **Watch replay shows all misses**. The app excludes these files from subsequent replay scans. If the batch exceeds the system command length, drag the files from the folder that opens into lazer. Temporary batches are cleaned up on a later import after 48 hours.

## Scan history

Every finished scan is kept, and the scan list in the results view opens any earlier one.

The cross next to an older scan, or "Delete older scans" at the bottom of the list, deletes scans for good after a confirmation. The newest scan always stays.

## Hall of Copium

Published scans go to the Hall of Copium on [osu.scans.moe](https://osu.scans.moe/rankings). Its Reworks top ranks players by the pp all the reworks together took from them or gave, and its Lost top by the pp their lost plays would bring, with single plays ranked by the pp they lost on one map. Loved and Unranked rank by the pp those plays would bring. Every player has a page with the lost plays, the Milestones, the Potential Top and the lost plays fixed since. Every published scan is checked against osu!, and the Lost top shows whether the check passed.

<p align="center"><img src="docs/images/site-profile.webp" width="900" alt="A player's page on the website: the player summary, the milestones and the lost plays"></p>

## Command line

`osu-scans` finds the osu! folder and remembers it, reads the player name and the Songs folder from the osu! config, calculates pp for your replays and prints the plays that ScoreV1 overwrote, best first. It never writes to the osu! folder. `osu-scans --help` lists the options with examples and shows where the settings, keys and map data are kept.

- `--all` also shows loved and unranked maps; `--sort date`, `--limit N` and `--json` change the output.
- `osu-scans potential` shows your top 200 as it would be if ScoreV1 had kept your best plays: the potential pp and accuracy, and which lost plays would be in it.
- `--check-missing` also finds lost plays on maps you no longer have in Songs. It downloads only the maps that can hold a lost play into the map cache; the first run takes a few minutes.
- `osu-scans login --agree` agrees to the terms and logs in with your osu! account in the browser: the scans you send, their pictures and lost replays become public on the osu!Scans site. Then your player and the statuses of your maps come from the osu!Scans server. Maps it already knows come back at once; new ones wait in its queue, which asks osu! for all players together within the osu! rate limit, and a wait counts down on the progress bar. The browser has to run on the same computer as the program; over SSH, use your own keys.
- `osu-scans login --keys` saves the keys of your own osu! OAuth application (create one at https://osu.ppy.sh/home/account/edit), and the program then asks the osu! API itself: the first run asks about the statuses and ranked dates of your maps, about 180 requests for a few thousand maps, and later runs only about new maps; statuses that can still change are asked again once a week. Long steps show a progress bar with the time left. `--offline` stays offline, `osu-scans logout` logs out and deletes the keys. `OSU_SCANS_CLIENT_ID` and `OSU_SCANS_CLIENT_SECRET` work instead of saved keys.
- `osu-scans submit` scans like the window, keeps the scan in the history, publishes it in the Hall of Copium and sends the replays of the lost plays in your Potential Top; `osu-scans replays` later sends the ones that had to wait. It needs `osu-scans login --agree`: a scan belongs to an osu! account, so your own keys are not enough. The server takes five new scans an hour from each account.
- `--osu-dir`, `--player` and `--songs-dir` override the detection. Options of a command go after it: `osu-scans potential --limit 100`.
- `--timings` prints how long each step took.
- `osu-scans scan --output replays.json` dumps every replay of the player with its beatmap and pp, for checks. For checks too, the table and `osu-scans potential` take a hidden `--maps <file>` that uses another map catalog instead of the saved one.

## Privacy

The program has no telemetry. It goes online for these things and nothing else:

- logging in opens osu!'s login page through the osu!Scans server, which keeps your osu! ID, your name and your earlier names, the session of the program and which version of the terms you agreed to and when; the program keeps the session in its settings folder, and logging out ends it on the server;
- saving keys, in the window or with `osu-scans login --keys`, checks them with the osu! API;
- the window looks up your player when it starts, for the account card, and loads your avatar from a.ppy.sh;
- a scan asks about your player, your online top and the statuses of your maps; the check for missing beatmap IDs also downloads the `.osu` files of the maps you no longer have from osu.ppy.sh;
- with your keys these questions go to the osu! API; without them they go to the osu!Scans server at osu.scans.moe, which gets the player name and the beatmap ids and md5 hashes of the maps that can hold a lost play, and asks osu! for them. The server keeps the map statuses for everybody and the player answers for five minutes, and counts the requests of each account per day to share the queue fairly;
- the results load the map covers from assets.ppy.sh;
- once a day, and from Check for updates in About, the window asks GitHub for the latest release, or the mirror at osu.scans.moe/dl when GitHub does not answer, and downloads a newer signed release from there;
- when its table of ranked and loved maps is a month old, the window and the command line download a new one from osu.scans.moe/dl/maps, at most once a week; the request carries nothing about you;
- with the osu! login and your agreement to the terms, every finished scan of your own is public on the osu!Scans site: your player, your lost plays, the Potential Top, the pp history and the Unranked PP, its pictures and the replays of the lost plays in your Potential Top. Scans made before you agreed stay private. Your data is deleted on request, through the address in the privacy policy.
- Restore uses the signed-in account through the osu!Scans server. The server caches responses for five minutes. The app keeps progress and the full score archive locally. The published scan can include reconstructed milestones, labelled separately.
- Restore maps downloads the missing beatmap sets from catboy.best, mirror.hinamizawa.ai, osu.direct, beatconnect.io or dl.sayobot.cn, trying the next one when a mirror fails; the requests carry only the set ids;

Your keys and settings stay on your computer, and with your own API keys so do your scans. The full [privacy policy](https://osu.scans.moe/privacy) and the [terms of use](https://osu.scans.moe/terms) are on the website; logging in with osu! needs your agreement to both.

## Build from source

With the current stable Rust:

    cargo install --locked --path crates/osu-scans-gui
    cargo install --locked --path crates/osu-scans-cli

On Linux the window needs the fontconfig development files (`libfontconfig1-dev` on Debian and Ubuntu). After installing, `packaging/linux/install.sh` adds the launcher entry and the icons.

## Credits

- [osu-web](https://github.com/ppy/osu-web) artwork © ppy Pty Ltd (AGPL-3.0), the grade and mod icons and the guest avatar.
- [rosu-pp](https://github.com/MaxOhn/rosu-pp) by MaxOhn (MIT), the pp calculation, through a fork.
- [rosu-pp-older](https://github.com/MaxOhn/rosu-pp-older) by MaxOhn (MIT), the pp systems of earlier years, through a fork.
- [Slint](https://slint.dev) (GPLv3), the window toolkit.
- [Fredoka](https://fonts.google.com/specimen/Fredoka) (OFL 1.1, the licence is in `crates/osu-scans-gui/assets/OFL.txt`).
- [Font Awesome Free](https://fontawesome.com) (CC BY 4.0), the icons.
- [Twemoji](https://github.com/jdecked/twemoji) (CC BY 4.0), the lemon; the app icon adds a violet shadow behind it.
- The Rust libraries in the programs and their licenses are in `THIRD-PARTY-LICENSES.txt` of every release.

## License

[AGPL-3.0-only](LICENSE)

Copyright (c) 2026 KZ_Lemon4ik
