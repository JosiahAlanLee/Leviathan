# Album publishing through Imprint

Desktop only. **Output → Album…** collects exported WAVs into an album folder
and publishes the album to your AT Protocol account as plyr.fm records. The
upload is done by [Imprint](https://github.com/JosiahAlanLee/Imprint), a
separate command-line program. Leviathan has no network code and never sees
your sign-in.

Publishing is public and Imprint only creates records. A typo in a published
title cannot be corrected from Leviathan. For that reason the window always
goes through an offline preview and a second confirmation.

## What you need

- Imprint with `--json` and `--meta` support, installed with
  `cargo install --path . --locked` from its repository. To use a copy that is
  not on the search path, set `LEVIATHAN_IMPRINT` to its full path before
  starting Leviathan.
- FFmpeg with ffprobe and libmp3lame, which Imprint uses to encode.
- An AT Protocol account whose server allows localhost sign-in, and its DID.
  A handle such as `name.example` is not accepted.

If Imprint is missing or too old, the Publish section says so and offers
**Check again**.

## Build the album

1. Export each song from **Output → Export…** as a single WAV. Stems, ByteBus
   folders, MP4 and release folders are not queued.
2. Open **Output → Album…**, type a folder path and choose **Open or create**.
3. Choose **Add last export**, or type the path of any rendered `.wav` and
   choose **Add WAV**. The file is copied into the album's `tracks` folder, so
   exporting to the same path again does not change a queued track.
4. Fill in Title and Artist. Tags (comma separated), a PNG or JPEG cover and
   notes are optional. Notes appear on the preview page only.
5. Give every track a title. Use **Up**, **Down** and **Remove** to set the
   order. Remove takes a track off the list and leaves its WAV in the folder.

The album is saved to `album.json` after every change. Reopen the same folder
in a later session to continue. The tracker does not take keys while the
window is open.

## Preview

Type the account DID and choose **Prepare preview**. The DID is asked for each
time and is not written to `album.json`.

Leviathan creates the next free `release-NN` folder in the album, with the
masters numbered in play order, and runs `imprint import` and `imprint plan`.
Nothing is uploaded. When it finishes the window lists the album name, each
track's title, artist and length, the path of the preview page and the plan's
SHA-256.

Open `release-NN/plan/site/index.html` in a browser and listen. Changing any
album text, the order or the track list withdraws the preview, and a new one
must be prepared.

## Publish

Tick **I listened to the preview and checked every title**, then choose
**Publish publicly**. Imprint opens your browser to sign in. If no browser
appears, the window shows the address to open. Progress is reported per track,
and each record is read back from your server before the album is reported as
published.

If publishing stops part way, choose **Retry publishing**. Imprint continues
from the same plan and does not duplicate records. Keep the `release-NN`
folder: it is the only record of what was published and the only way to
resume.

plyr.fm lists new records on its own schedule. `imprint indexed
release-NN/plan` checks whether it has.

## Folder layout

```
my-album/
  album.json            title, artist, tags, cover path, notes, track list
  tracks/               copies of the queued WAVs
  release-01/
    masters/            001.wav, 002.wav … and the cover
    meta.json           the text passed to imprint import --meta
    plan/               Imprint's plan and the preview site
```

Each preview makes a new release folder. Folders of discarded previews can be
deleted by hand.

## Limits

- Not available in the Android build.
- Live optical audio cannot be exported offline, so it cannot be queued
  directly. Record it with **Keep capture** as the export dialog describes.
- Each MP3 must fit plyr.fm's 100 MiB limit, a cover 10 MB, and an album 500
  tracks. Imprint checks titles, artists, tags and descriptions against
  plyr.fm's limits before it encodes anything.
- Per-track artists and per-track tags are not editable here. Every track
  takes the album's artist and tags.
