# ADR-0022: Up next, and a skip button for intros

2026-12-30. The user: a popup for the next episode when an episode's credits start, from a database or found in the
picture and sound, per episode; else a set time before the end by the episode's length; and a skip button for the title
sequence if that can be had the same way.

## What was measured (on the user's episodes, 2026-12-30)

| Source | Credits | Intro |
|---|---|---|
| Chapters named so in the file | 11 % | 8 % |
| IntroDB (introdb.app) | 50 % | 57 % |
| Either | 54 % | 58 % |

- Against files whose own chapters name the credits, IntroDB's start is within 10 s for 86 % (93 episodes, median 3 s off);
  its intro's start within 5 s for 86 %, its end for 77 % (79 episodes; one show's season is about 80 s off).
- Its credits' end is often not the file's end; its start is as good then. So the end isn't used to judge a row.
- For an episode without a time whose show has three others: the median length of those credits, counted from the file's
  end, is within 10 s of the truth for 78 %. That covers two thirds of those left; about 14 % are guessed by length alone.

## Decision

1. **Where the credits start**, the first there is: a chapter of the file named so; IntroDB's row for the episode; the
   show's usual length (the median of three or more of its other episodes' rows, its season's first) from the end; a set time
   from the end by length (under 15 min: 15 s; under 40: 30 s; under 60: 45 s; else 60 s). A time from the file or IntroDB
   counts only in the last quarter of the file and at least 5 s before its end.
2. **The intro**, the first there is: a chapter named so, to the next chapter; IntroDB's row. Only one that starts in the
   first half and lasts 5 s to 5 min. Never guessed: without a time there is no button.
3. **IntroDB's open data, not its API.** The whole export (1.7 MB, daily, ODbL 1.0) is kept on the box and looked up there,
   so nobody is told what is watched. Fetched at most once a week, only while one of the two settings is on, checked against
   the manifest's sha256. Credited in the README beside TMDB and MDBList, not on screen (the user, 2026-12-17: no notice of
   a service's on the box): "Contains data from IntroDB (introdb.app), available under the ODbL."
   TheIntroDB (theintrodb.org) was left out: it is asked per episode, and has no open data.
4. **The next episode** is the one that follows in the show's order and is on the box: the next number of the season, or the
   first of the next season after the season's last. None over a gap (an episode missing), and none for specials.
5. **The popup** comes when the credits start; OK plays the next episode at once (from a second after the card came
   up, as for Skip intro's button; until then OK pauses, as ever), Back puts it away. Left alone, the
   episode plays to its end and the next one then starts by itself; put away, it doesn't. So a wrong time never cuts anything.
6. **An episode is watched** once its credits start, if that is before the usual mark.
7. **Two settings**, both on by default: `player.up_next`, `player.skip_intro`.
8. **Not now:** finding intros and credits by comparing episodes' sound. It reads some 10 minutes of two episodes (0.3 to
   5 GB) from the share for each; to look at if the open data proves too thin.

## The boundary

`LibraryEvent::Marks` (`tern-api`, `library`'s comment "Up next"), once per library `Play` of an episode, after its
`Media`. The core decides all of 1, 2, 4, 6 and 7 (a setting that is off leaves its part out); the UI only shows it.
