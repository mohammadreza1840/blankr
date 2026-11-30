# Speed and memory: version 2 against version 1

Measured on 2026-11-30 on macOS, comparing blankr. 2.0.3 (the published download) with version 1.5.1 (the last Swift version, built from its tag in Release mode).

**How.** GitHub Actions virtual Macs (Apple M1, 7 GB), macOS 15.8 and 26.7. Each opening was repeated 7 times, alternating between the two versions, from a clean state, after one uncounted first start of each. Only the editor's own process is counted, in both versions. The background panel is a separate process that version 1 didn't have (about 13 MB when idle, on an M2 Mac).

- **Window:** time from asking macOS to open the app until its window is on screen.
- **Finished:** until it stops working, highlighting included.
- **Memory:** physical footprint ten seconds after the window appears.

All figures are medians.

## macOS 15

| Opening | Version | Window (ms) | Finished (ms) | Processor (ms) | Memory (MB) |
|---|---|---|---|---|---|
| Empty window | 1.5.1 | 603 | 1104 | 526 | 23.0 |
| | 2.0.3 | 543 | 947 | 364 | 15.0 |
| Short note | 1.5.1 | 613 | 1635 | 536 | 24.1 |
| | 2.0.3 | 487 | 1547 | 359 | 15.8 |
| Code, 300 lines | 1.5.1 | 698 | 1277 | 631 | 36.2 |
| | 2.0.3 | 492 | 966 | 373 | 18.8 |
| Code, 20,000 lines | 1.5.1 | 4010 | 6585 | 6769 | 213 |
| | 2.0.3 | 1120 | 3564 | 3066 | 163 |

## macOS 26

| Opening | Version | Window (ms) | Finished (ms) | Processor (ms) | Memory (MB) |
|---|---|---|---|---|---|
| Empty window | 1.5.1 | 725 | 1174 | 647 | 27.1 |
| | 2.0.3 | 562 | 1025 | 362 | 19.4 |
| Short note | 1.5.1 | 705 | 1821 | 617 | 27.8 |
| | 2.0.3 | 626 | 1634 | 477 | 20.4 |
| Code, 300 lines | 1.5.1 | 844 | 1166 | 783 | 41.1 |
| | 2.0.3 | 615 | 1017 | 472 | 24.4 |
| Code, 20,000 lines | 1.5.1 | 3297 | 5489 | 6004 | 201 |
| | 2.0.3 | 1445 | 5045 | 4663 | 68 |

## What can be said

- Memory was lower in every case: 28–35% lower with an empty window, 23–66% lower with a 20,000-line file.
- The window appeared sooner in every case. A 20,000-line code file was on screen 2.3 to 3.6 times sooner; highlighting it finished 8% to 46% sooner.
- Size is **not** smaller. Version 2 is 4.4 MB installed and runs on Apple silicon and Intel, with the panel; version 1 was 1.7 MB, for Apple silicon only and without a panel.
- Windows has no comparison: version 2.0 was the first Windows download.

Virtual machines are slower and noisier than a real Mac, so compare the two versions with each other rather than reading the times as what your Mac will show.
