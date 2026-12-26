# Diagnostics and crash reports

Press **Diagnostics** at the left, or Ctrl+3. You find here:

- **Copies of SixM**: every `sixm-client.dll` in the mods folders, and which one the game loads. **Remove** deletes an
  extra copy.
- **What SixM last said**: how far the last start came, and its last error.
- **Last lines of the log**

## Make a report

A report is one zip file that helps somebody find the problem.

1. Press **Prepare a report**. The launcher shows every file that goes into it.
2. Press **Write the zip**. The file is in a folder `exports` beside the launcher, or in
   `%LOCALAPPDATA%\SixM\exports`. The launcher shows it to you.

The report stays on your computer until you send it. You can give the file to the people who help you.

## Send it to SixM

You need an account. After the zip is written, press **Send it to SixM** and confirm. The launcher shows a number:
name it when you ask for help. Only the people who run SixM can read the report, and it is deleted after 30 days.

## What is in a report

The logs of SixM, its last status, your settings, and facts about your computer such as the system, the layer and its
folders, the graphics card, its driver and when that driver last stopped responding. When you run a server on the same
computer, its log is in it too. Names, addresses and tickets are taken out of the texts.

Unless you have switched it off in [Settings](settings.md), the log of your layer is in it too: what the layer printed
during the last three starts from SixM, and the log that it writes itself. The launcher keeps what a layer prints in
`%LOCALAPPDATA%\SixM\layer-logs`, on Linux in `~/.local/state/sixm/layer-logs`.

**A crash dump is different.** It is a picture of the memory of the game, with whatever was in it, and nothing can be
taken out of it. To leave dumps out, turn off **Put crash dumps into reports** in [Settings](settings.md) before you
prepare the report.

SixM writes a crash record and a dump when the crash happened inside SixM, or when nothing else handled it. When your
layer or the game takes over a crash with its own reporting, SixM may have none: send theirs.

## Next

- [When something is wrong](problems.md)
- [What leaves your computer](privacy.md)
