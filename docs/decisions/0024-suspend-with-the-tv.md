# 0024: The box sleeps and wakes with the TV

2026-12-31. Status: accepted. Asked for by the user: suspend to memory whenever the TV is
switched off and says so over CEC, wake over CEC too, with a setting to switch it off, on by
default. Replaces the user's word of 2026-12-12 that the box stays awake with the TV off.

## Decision

1. **The setting** `power.suspend_with_cec`, a switch, on by default, applied at once. Where the
   kernel can't suspend to memory ("deep") it is off and can't be changed.
2. **To sleep.** The TV's standby stops a file as before (its place is kept). 10 s later the box
   suspends, unless the TV is back or a key was pressed. Always `systemctl suspend`, never the
   kernel's file: a sleep while `tern-cec-wake` writes the bootloader would be a restart, and
   systemd refuses it then.
3. **Held back,** looked at every 5 s, each reason once in the journal: a file is open; the
   library's database is checked or repaired; a backup is restored, or made on asking; the phone's
   setup page is open; settings aren't saved; the box or the program is ending; somebody is
   connected over SSH, or was in the last minute (an update is copied over several connections). A
   connection to the file shares doesn't hold it back: a computer that keeps a share open would
   keep the box awake for good. An update copied to `Update` needs the TV on until it is there. A
   weekly backup that is due is made first, waited for 15 s at most.
4. **It doesn't sleep** (refused, or no sign of a sleep within 30 s; the journal says what the
   kernel gives for it): once more after 60 s unless the TV or a key came since, then not until
   the TV's next standby.
5. **Waking** is the bootloader's (`tern-sleep` keeps its settings): the TV switching to the box
   or sending it its power key, or a hot plug. Tern isn't told that it slept, nor by what it was
   woken: it sees the clocks, or the kernel's count of suspends, either alone being enough. It
   then claims its CEC address anew, since the driver comes back
   without it; has the TV's connector probed; has the UI draw again; and asks the TV whether it
   is on.
6. **The TV on, or a key:** the box stays awake; the network's address is waited for (20 s at
   most), then the shares, then the library, Radarr, Sonarr and TMDB are looked at as at a start.
   A title played before its share is back waits for it (45 s at most) and then starts.
   The box never makes itself the TV's source.
7. **The TV still off** a minute after the wake (it says so, or says nothing and no EDID is
   there; a TV may pulse its hot plug in standby): the box sleeps again. After the third such
   wake within 30 minutes it stays awake until the TV's next standby, so it doesn't go to and
   fro all night.

8. **The box never wakes the TV** (the user, 2026-12-31): it only listens for the TV's sleep and
   wake. Image View On and Text View On are refused where frames are sent, the firmware is told
   to announce nothing at a start (`hdmi_ignore_cec_init=1`, a line of LibreELEC's own
   `config.txt`: check it at a sync), and Active Source is only an answer: to the TV selecting
   the box, or asking who is active.

## What it doesn't do

- A box started with the TV off stays awake: the TV's standby message is what puts it to sleep.
- Asleep it can't be reached, scans nothing and gets nothing from Radarr or Sonarr; what came
  meanwhile is looked up at the wake. Wake-on-LAN isn't possible on this board.
- No UI can ask for a sleep yet (`tern_api::power` has the restart and the shutdown only).
