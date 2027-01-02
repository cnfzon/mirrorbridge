# Performance baseline

CPU time of the orchestrator. The first two sections are the core at step S2, and the others are the actor, [step S3](#actor) and [step S4](#the-actor-before-and-after-step-s4), and both in [step S5](#step-s5-retries-and-reconnects) and [step S6](#step-s6-the-recovery). The core was measured on 2026-12-27 on the branch of P1B-3, step S2, after the fixes of the [external review](phase-1b3-s2-design.md#15-external-review-of-2026-12-27). It is a reference to notice regressions. **It is not the latency of a tap or of the picture**, which needs a phone, a network and the adapters of later phases, and it is no result of the Windows target PC.

| | |
|---|---|
| Command | `cargo bench -p mirrorbridge-orchestrator --bench reducer` |
| Machine | Shared cloud VM, 4 cores, Intel Xeon at 2.30 GHz, Linux |
| Compiler and profile | rustc 1.100.1, `bench` profile (optimized) |
| Method | Two clock readings around one call. The clock itself costs about 35 ns, which is not subtracted. |
| Runs | The code before the fixes (`db5ff5b`) and after them alternated, five times each. Each value is the median of the five runs, and "Max" the highest value of all. |
| Not measured | Windows, other CPUs, an executor, any I/O |

| Operation | Before, median ns | Median ns | P95 ns | P99 ns | Max ns | Samples per run |
|---|---|---|---|---|---|---|
| Reading the clock | 28 | 28 | 29 | 34 | 83732 | 200000 |
| Session derivation (groups of 100) | 2 | 2 | 2 | 2 | 401 | 20000 |
| Gate evaluation (groups of 100) | 3 | 2 | 2 | 3 | 578 | 20000 |
| Admission of a command | 54 | 54 | 56 | 74 | 26446 | 200000 |
| Transition: time only | 381 | 381 | 399 | 576 | 111434 | 200000 |
| Transition: a new frame | 414 | 405 | 436 | 501 | 97443 | 200000 |
| Transition: a command is dispatched | 448 | 464 | 492 | 751 | 151734 | 200000 |
| Transition: a stale event | 158 | 161 | 166 | 172 | 60935 | 200000 |
| Geometry: a change closes input | 414 | 420 | 450 | 626 | 1490010 | 200000 |
| Cleanup: a release returned | 397 | 401 | 444 | 611 | 268682 | 200000 |
| Geometry: the acknowledgement asks for the second reading | 412 | 413 | 445 | 614 | 80449 | 200000 |
| Geometry: the second reading commits | 443 | 441 | 463 | 563 | 573751 | 200000 |
| Event snapshot without news | 433 | 433 | 457 | 494 | 238699 | 200000 |
| Event snapshot with three events | 465 | 468 | 505 | 783 | 111751 | 200000 |
| Next deadline (groups of 100) | 78 | 73 | 76 | 164 | 989 | 20000 |
| Liveness evaluation (groups of 100) | 8 | 8 | 9 | 10 | 1201 | 20000 |
| Probe: the next one is requested | 619 | 614 | 647 | 988 | 89466 | 200000 |
| Probe: one is due and the stream ends | 609 | 612 | 652 | 819 | 72680 | 200000 |
| Probe: it was sent | 407 | 411 | 432 | 526 | 267671 | 200000 |
| Probe: it was answered | 392 | 405 | 422 | 492 | 162114 | 200000 |
| Probe: an answer of an old epoch | 161 | 162 | 166 | 178 | 89356 | 200000 |
| Probe: an answer arrives twice | 387 | 395 | 420 | 464 | 56779 | 200000 |
| Liveness: a slow probe closes input | 640 | 656 | 693 | 878 | 134198 | 200000 |
| Liveness: the second fast probe opens input | 400 | 405 | 426 | 472 | 78033 | 200000 |
| Pipeline: the decoder fails and input closes | 433 | 434 | 466 | 575 | 935883 | 200000 |
| Catch-up after a loop that stood still for 60 s | 1151 | 1145 | 1198 | 1573 | 118362 | 200000 |
| Replay: 12711 events, for each event | 432 | 429 | 449 | 456 | 614 | 500 |
| One hour with probes: 28800 events, for each event | 487 | 481 | 503 | 515 | 801 | 200 |
| Queue: a command goes straight out | 600 | 599 | 648 | 687 | 104535 | 200000 |
| Queue: a command waits behind 0 | 497 | 499 | 536 | 571 | 129044 | 200000 |
| Queue: a command waits behind 63 | 1497 | 1477 | 1543 | 2145 | 212281 | 200000 |
| Queue: a full queue refuses a command | 1722 | 1678 | 1744 | 2360 | 539157 | 200000 |
| Queue: 1 command waits and nothing is due | 397 | 406 | 425 | 477 | 68271 | 200000 |
| Queue: the first of 1 is sent | 735 | 728 | 773 | 838 | 101111 | 200000 |
| Queue: 64 commands wait and nothing is due | 1187 | 1169 | 1218 | 1471 | 3692234 | 200000 |
| Queue: the first of 64 is sent | 1568 | 1585 | 1638 | 2227 | 250287 | 200000 |
| Queue: relative movements are added | 534 | 523 | 564 | 597 | 72376 | 200000 |
| Queue: scrolls are added | 528 | 528 | 572 | 606 | 79351 | 200000 |
| Queue: the newest position stays | 585 | 589 | 623 | 656 | 1402411 | 200000 |
| Queue: a text of 64 bytes waits | 512 | 530 | 568 | 614 | 70309 | 200000 |
| Queue: a text of 64 bytes in 1 MiB waits | 513 | 554 | 596 | 667 | 217956 | 200000 |
| Queue: a text of 64 KiB waits | 762 | 766 | 1514 | 1646 | 193986 | 200000 |
| Queue: a late command of the last session | 89 | 90 | 95 | 97 | 35976 | 200000 |
| Queue: 1 command expires | 694 | 692 | 746 | 812 | 223609 | 200000 |
| Queue: 64 commands expire | 17594 | 18023 | 20788 | 30658 | 2147670 | 200000 |
| Queue: input closes with 64 commands | 1766 | 1804 | 1894 | 2397 | 3185916 | 200000 |
| Queue: a lost end closes input | 2388 | 2453 | 2589 | 3581 | 234301 | 200000 |
| D4: a tap asks for a probe and waits | 588 | 591 | 648 | 678 | 77747 | 200000 |
| D4: another tap waits for the same probe | 673 | 664 | 702 | 739 | 92787 | 200000 |
| D4: the answer sends the tap | 522 | 536 | 562 | 621 | 238809 | 200000 |
| A mouse with 1,000 Hz: 142259 events, for each event | 513 | 502 | 512 | 515 | 541 | 50 |

- The column "Before" is `db5ff5b` with the same benchmark file, measured in the same minutes on the same machine.
- **The fixes cost nothing that can be measured.** Every row differs by at most 7%, apart from the gate evaluation with 3 and 2 ns, and the medians of one row differ by up to 60% between two runs. Only a text with spare capacity has a reason to be slower: it is copied once into a smaller buffer, about 40 ns for 64 bytes.
- The machine was quieter than for the baseline before, so the values are lower than in older versions of this page. They must not be compared with each other. Measured side by side at `db5ff5b`, step S2 had made an ordinary transition up to about 140 ns slower than S1.
- Everything that depends on the number of waiting commands grows with it. The worst case is 64 commands that expire one after the other: about 18 µs. This time grows with the square of the number, which cannot exceed 64.
- "A mouse with 1,000 Hz" is one minute of virtual time with 60,000 movements, which became 7,200 commands: exactly 120 for each second.
- The first three rows are the time of one operation. Derivation, gate, next deadline and liveness are too fast for one measurement, so a sample is the mean of 100 calls. A replay sample is the mean of all events of the trace. The maxima include interruptions by the operating system and by other machines on the same host. They say nothing about the reducer.

## Memory

| Item | Value |
|---|---|
| `State`, `Event`, `Effect` | 1,920, 112 and 112 bytes. The fixes of the review do not change them. |
| One result | 80 bytes (before the review: 64), because it names its session |
| One waiting command | 160 bytes, plus its text or contacts |
| Full queue | 10,240 bytes, and at most 65,536 bytes of text and contacts |
| Two states during a transition, both with a full queue, with growth, results and effects | About 190 KB, calculated for the worst case, so below 200 KiB. **Without the event**, which belongs to its sender. |
| The same before the review | No limit: a buffer of 1 MiB around one byte stayed in the new state (CR-13) |
| Effects of one transition | At most 16 by contract. A transition contains at most one request for a probe and one dispatch. |
| Results of one transition | At most 65 |
| Probes in the state | 1 requested, 4 unanswered, 1 answered |

Heap allocations of one transition:

| Transition | Allocations | Bytes |
|---|---|---|
| Without effects, gestures and commands | 0 | 0 |
| With effects | 1 | 448 |
| A command goes straight out | 4 | 1,536 |
| 64 commands wait and nothing is due | 1 | 10,240 |
| The first of 64 is sent | 4 | 11,136 |
| A command waits behind 63 | 2 | 30,240 |
| 64 commands expire | 6 | 20,160 |
| Input closes with 64 commands | 3 | 15,808 |

A pressed button, finger or key needs one more, and so does each waiting text or list of contacts, because a transition copies the state. `admit()` and `next_deadline()` need none.

The four rows with results grew by 16 bytes for each result that has space, calculated from the measured ones before the review. The allocations were counted with a throwaway allocator outside the repository. No test checks them. The limits of the queue, the results, the effects and the state are checked by the property tests.

## Actor

Step S3 after its hardening, measured on 2026-12-28 at `ef6a6e2`, and before it at `9b92482`: `cargo bench -p mirrorbridge-orchestrator --bench actor`. Both versions ran alternately, five times each, on the same kind of machine as above. Each value is the median of the five runs, and "Max" the highest value of all. The mock answers at once and the ports do nothing, so this is the cost of the actor alone. **It is no latency on Windows and none of an iPhone.**

| Operation | Before, median ns | Median ns | P95 ns | P99 ns | Max ns | Samples per run |
|---|---|---|---|---|---|---|
| Reading the clock | 31 | 26 | 33 | 37 | 30,163 | 100,000 |
| Poll without any work | 328 | 354 | 424 | 487 | 130,382 | 100,000 |
| Batch with one event | 1,055 | 1,080 | 1,129 | 1,400 | 170,158 | 100,000 |
| Batch with 6 events | 1,999 | 2,069 | 2,161 | 3,350 | 948,439 | 100,000 |
| Batch with many closing reasons | 5,621 | 6,124 | 9,553 | 17,221 | 96,752 | 10,000 |
| Send a command and start it | 2,476 | 2,649 | 3,431 | 4,804 | 276,455 | 10,000 |
| The command ends, and the reducer hears it | 1,303 | 1,401 | 1,847 | 2,344 | 177,711 | 10,000 |
| Send a lock: drop the future, start the release | 3,146 | 3,312 | 4,591 | 6,791 | 133,155 | 10,000 |
| The grace time ends | 3,948 | 4,093 | 5,225 | 8,913 | 164,700 | 10,000 |
| Send a lost input: request and start the release | 1,592 | 1,667 | 2,179 | 2,843 | 141,801 | 10,000 |
| Send UserStop during a command: start the release | 3,095 | 3,244 | 4,573 | 6,382 | 227,109 | 10,000 |
| A tap that needs a new probe | 2,530 | 2,561 | 3,407 | 4,776 | 88,158 | 10,000 |
| The last look at the evidence, until `execute` is called | — | 264 | 354 | 474 | 23,071 | 10,000 |
| Full inbox: refuse a tap | 57 | 55 | 58 | 61 | 26,429 | 100,000 |
| Full inbox: refuse an end that is lost already | 82 | 82 | 83 | 87 | 118,698 | 100,000 |
| Reject an event of an old stream | 43 | 44 | 45 | 53 | 36,924 | 100,000 |
| Full inbox and full queue: one poll | 19,963 | 20,486 | 25,725 | 38,215 | 191,210 | 2,000 |
| Read a snapshot of the event channel | 59 | 59 | 61 | 65 | 113,596 | 100,000 |

- **The hardening costs about 4% in the median over all rows**, at most 9% in one row. That is below 0.6 µs everywhere. The new parts are the second check right before `execute` and the times of locks and calls.
- "The last look at the evidence" is the time from the last reading of the clock to the call of the backend (CR-15). Its maximum is what was seen here, and no upper bound: the system can pause the thread there for longer.
- "Full inbox and full queue" is the longest poll: 8 turns, and 64 commands wait in the queue. Then the actor returns and wakes itself.
- One batch with six events costs about as much as two single ones, because it is one transition.
- 600 s of virtual time with a busy user, 133,681 polls and 56,885 commands, took 340 ms: 2,548 ns for each poll, and 2,305 ns before.
- The maxima include interruptions by the operating system and other machines on the same host.

### Memory of the actor

| Item | Value |
|---|---|
| `State`, `Event`, `Effect`, `CommandEnvelope` | 2,048, 112, 112 and 128 bytes. Before the hardening, `State` had 1,920. |
| Future of the actor, with the ports of the benchmark | 6,016 bytes, before 5,728 |
| Largest batch | 92 events and 96 effects by contract. The rules allow 85 events and 37 effects. The search found 13 effects at most. |
| Peak of one poll with three texts of 64 KiB: one running, one in the queue, one in the inbox | 197,488 bytes above its start. 263,152 if the senders fill the inbox again. |
| Everything at once: a running text, 64 texts in the queue, a full inbox, a full batch | 372,224 bytes above an idle actor. Calculated bound: about 440 KB. |

An older version of this page had 262,433 bytes for the three texts. That number contained a copy that the test rig made itself. The [record of the step](phase-1b3-s3-design.md#memory) has all numbers with their kinds.

The next table is from before the hardening:

| Poll | Allocations | Bytes | Peak above the start |
|---|---|---|---|
| Nothing to do | 1 | 16 | 0 |
| One event | 2 | 128 | 112 |
| A command starts | 11 | 4,816 | 3,936 |
| A command ends | 2 | 128 | 0 |
| A lock drops the command | 14 | 2,464 | 1,296 |
| `UserStop` during a command | 13 | 1,840 | 560 |
| Lost input | 6 | 848 | 560 |
| Full inbox and full queue | 56 | 87,168 | 10,672 |

The allocations were counted with a throwaway allocator outside the repository. No test checks them. The limits in number are checked by property P13.

### The reducer before and after step S3

Both versions ran alternately, three times each, on the same machine: step S2 (`5ca0d14`) and step S3 (`6a1fd51`). Each value is the median of the three runs.

| Operation | S2, median ns | S3, median ns | S2, P99 ns | S3, P99 ns |
|---|---|---|---|---|
| Transition: time only | 512 | 368 | 659 | 723 |
| Transition: a new frame | 364 | 384 | 683 | 734 |
| Transition: a command is dispatched | 538 | 456 | 836 | 935 |
| Transition: a stale event | 155 | 163 | 260 | 211 |
| Cleanup: a release returned | 357 | 585 | 686 | 774 |
| Event snapshot with three events | 580 | 668 | 908 | 821 |
| Probe: it was answered | 459 | 489 | 625 | 675 |
| Queue: a command goes straight out | 767 | 846 | 957 | 1,042 |
| Queue: the first of 64 is sent | 1,968 | 2,013 | 2,807 | 3,146 |
| Queue: 64 commands expire | 24,141 | 23,478 | 42,768 | 44,699 |
| Queue: a lost end closes input | 2,210 | 3,111 | 4,521 | 5,061 |
| D4: the answer sends the tap | 465 | 709 | 816 | 931 |
| A mouse with 1,000 Hz: 142259 events, for each event | 521 | 623 | 799 | 682 |

The machine was noisy: single rows moved between 0.72 and 1.64 times the old value, in both directions. The median over all rows is 1.11. So one transition is probably about a tenth slower than in S2, which is below 0.1 µs. The new parts are the time limit of a command and the sorting of a batch.

### The reducer before and after the hardening

The same two versions and the same method, `--bench reducer`:

| Operation | Before, median ns | After, median ns | Before, P99 ns | After, P99 ns |
|---|---|---|---|---|
| Transition: time only | 357 | 373 | 512 | 610 |
| Transition: a new frame | 374 | 393 | 550 | 627 |
| Transition: a command is dispatched | 432 | 438 | 612 | 734 |
| Transition: a stale event | 163 | 162 | 225 | 240 |
| Cleanup: a release returned | 369 | 391 | 450 | 585 |
| Event snapshot with three events | 426 | 450 | 569 | 654 |
| Probe: it was answered | 371 | 386 | 431 | 615 |
| Queue: a command goes straight out | 568 | 593 | 919 | 781 |
| Queue: the first of 64 is sent | 1,542 | 1,525 | 2,538 | 2,389 |
| Queue: 64 commands expire | 16,926 | 16,839 | 32,178 | 32,850 |
| Queue: a lost end closes input | 2,250 | 2,298 | 3,465 | 3,371 |
| D4: the answer sends the tap | 489 | 523 | 763 | 731 |
| A mouse with 1,000 Hz, for each event | 434 | 465 | 483 | 562 |

All 51 rows stayed between 0.97 and 1.07 times the old value, and the median over all rows is 1.04. `State` grew from 1,920 to 2,048 bytes, and a transition copies it.

## The actor before and after step S4

Step S3 (`c28b475`) and step S4 (`fdb9d76`), measured on 2026-12-28 on a cloud machine (Intel Xeon, 2.10 GHz, 4 cores, Rust 1.100.1). Both versions ran alternately, five times each, and nothing else ran. Each value is the median of the five runs, "Max" the highest value of all. **It is no latency on Windows and none of an iPhone.**

| Operation | S3, median ns | S4, median ns | P95 ns | P99 ns | Max ns | Samples per run |
|---|---|---|---|---|---|---|
| Reading the clock | 30 | 26 | 30 | 34 | 188,575 | 100,000 |
| Poll without any work | 360 | 336 | 356 | 391 | 167,792 | 100,000 |
| Batch with one event | 1,084 | 1,017 | 1,070 | 1,451 | 135,990 | 100,000 |
| Batch with 6 events | 2,052 | 2,011 | 2,679 | 3,938 | 306,885 | 100,000 |
| Batch with many closing reasons | 6,118 | 6,189 | 9,098 | 12,828 | 123,760 | 10,000 |
| Send a command and start it | 2,632 | 2,601 | 3,721 | 4,910 | 139,399 | 10,000 |
| The command ends, and the reducer hears it | 1,393 | 1,346 | 1,710 | 2,256 | 111,224 | 10,000 |
| Send a lock: drop the future, start the release | 3,295 | 3,333 | 4,518 | 8,350 | 57,201 | 10,000 |
| The grace time ends | 4,131 | 4,111 | 5,228 | 10,184 | 159,544 | 10,000 |
| Send a lost input: request and start the release | 1,672 | 1,623 | 2,174 | 2,876 | 36,911 | 10,000 |
| Send UserStop during a command: start the release | 3,196 | 3,309 | 4,786 | 7,322 | 233,463 | 10,000 |
| A tap that needs a new probe | 2,540 | 2,498 | 3,278 | 3,991 | 273,085 | 10,000 |
| Heartbeat: due, the call begins | — | 1,712 | 2,099 | 2,608 | 75,495 | 10,000 |
| Heartbeat: a whole good one, 3 polls | — | 5,333 | 7,351 | 12,250 | 167,602 | 10,000 |
| Heartbeat: the time limit | — | 4,556 | 5,539 | 9,495 | 331,684 | 10,000 |
| Heartbeat: the metrics fail, 3 polls | — | 8,198 | 11,117 | 30,515 | 1,984,482 | 10,000 |
| Heartbeat: the metrics return, 3 polls | — | 7,440 | 9,905 | 22,535 | 216,327 | 10,000 |
| Heartbeat: a tap interrupts it | — | 2,547 | 3,482 | 4,800 | 54,928 | 10,000 |
| Heartbeat: a tap has to wait for it | — | 1,694 | 2,033 | 2,631 | 83,915 | 10,000 |
| Heartbeat: the third failure in a row | — | 6,246 | 9,208 | 28,125 | 587,843 | 10,000 |
| Heartbeat: UserStop during it | — | 2,958 | 3,975 | 5,907 | 70,130 | 10,000 |
| Heartbeat: four reasons to close at once | — | 2,584 | 3,896 | 5,778 | 2,087,950 | 10,000 |
| The last look at the evidence, until `execute` is called | 276 | 294 | 383 | 549 | 100,292 | 10,000 |
| Full inbox: refuse a tap | 54 | 55 | 57 | 58 | 57,362 | 100,000 |
| Full inbox: refuse an end that is lost already | 81 | 81 | 84 | 85 | 290,246 | 100,000 |
| Reject an event of an old stream | 43 | 44 | 44 | 47 | 32,997 | 100,000 |
| Full inbox and full queue: one poll | 21,022 | 20,962 | 26,859 | 38,958 | 100,000 | 2,000 |
| Read a snapshot of the event channel | 61 | 61 | 62 | 63 | 27,252 | 100,000 |

- **Step S4 costs nothing that can be seen here.** The median over the rows that both versions have is 1.00 times the old value, between 0.87 and 1.07. For the rows of the reducer it is 0.95, between 0.73 and 1.00. The 0.73 is a row of 0.5 to 0.8 ns, so all of this is noise.
- A whole good check costs 5.3 µs of CPU time each second, without the work of a real backend.
- 600 s of virtual time with a busy user took between 2,439 and 3,326 ns for each poll, and 2,158 to 2,509 ns before. S4 has 1,800 polls more, three for each check.
- "The third failure" contains the first release after it. The maxima include interruptions by the operating system and other machines on the same host.

| Poll of a heartbeat | Allocations | Peak above the start |
|---|---|---|
| Nothing to do | 1 | 0 |
| The check begins | 9 | 832 bytes |
| The health part ends, the metrics begin | 6 | 80 |
| The metrics end | 3 | 0 |
| The metrics fail | 7 | 0 |
| The time limit | 8 | 704 |
| A tap interrupts the check and starts | 13 | 3,648 |

`State` has 2,080 bytes (2,048 before), the future of the actor 6,048 (6,016) and `Event` 128 (112). The allocations were counted with a throwaway allocator outside the repository, together with those of the test rig. No test checks them.

## The hardening of step S4

Before it (`55081a6`) and after it (`9d881f8`), measured on 2026-12-28 on the same kind of machine. Both versions ran alternately, ten times each, five times with the old one first and five times with the new one first. Nothing else ran. Each value is the median of the ten runs. **It is no latency on Windows and none of an iPhone.**

| Operation | Before, median ns | After, median ns | Before, P99 ns | After, P99 ns |
|---|---|---|---|---|
| Batch with one event | 1,028 | 1,045 | 1,446 | 1,698 |
| Batch with 6 events | 2,036 | 2,034 | 3,484 | 3,652 |
| Batch with many closing reasons | 6,155 | 6,268 | 15,018 | 18,268 |
| Send a command and start it | 2,690 | 2,726 | 4,674 | 5,826 |
| The command ends, and the reducer hears it | 1,380 | 1,414 | 2,224 | 2,508 |
| Send UserStop during a command: start the release | 3,276 | 3,358 | 6,336 | 9,568 |
| A tap that needs a new probe | 2,490 | 2,532 | 4,614 | 5,364 |
| Heartbeat: a whole good one, 3 polls | 5,427 | 5,542 | 12,404 | 13,838 |
| Heartbeat: the time limit | 4,606 | 4,608 | 10,247 | 11,398 |
| Heartbeat: the metrics fail, 3 polls | 8,526 | 8,739 | 31,144 | 31,225 |
| Heartbeat: a tap interrupts it | 2,512 | 2,560 | 5,086 | 4,982 |
| Heartbeat: a tap has to wait for it | 1,656 | 1,690 | 2,322 | 2,558 |
| Full inbox and full queue: one poll | 20,574 | 20,610 | 37,336 | 38,380 |

- **The actor is about 2% slower in the median and 11% in the P99**, over all 28 rows (median: 0.98 to 1.08 times the old value, P99: 0.94 to 1.51). It is higher in 20 and 23 of the rows and in both orders of the runs, so it is probably not only noise. In absolute terms it is at most 0.3 µs in the median and mostly less than 2 µs in the P99.
- The likely reason is the larger state, which each transition copies `[ASSUMPTION]`: `State` has 2,128 bytes (2,080 before), because the barrier remembers what it has heard. The future of the actor has 6,144 (6,048), and `Event` still has 128.
- The 16 rows of the reducer, five runs: 1.00 times the old value, between 0.79 and 1.04.

**Master Task 007.4.2 (2026-12-29) changes no product code,** so these numbers stay and were not measured again. How long CI takes is in [testing.md](testing.md#before-and-after). The [design of S5](phase-1b3-s5-design.md#8-bounds) expects about 260 more bytes of `State`, to be measured then.

## Step S5: retries and reconnects

Measured on 2026-12-29 on an Intel Xeon at 2.80 GHz with 4 cores (shared cloud VM, Linux, `bench` profile). `main` (`1e63cce`) and the branch of step S5 ran alternately, five times each, and nothing else ran. Each value is the median of the five runs, and "Max" the highest value of all. **It is no latency on Windows, none of an iPhone and none of a network.** The other sections come from another CPU, so compare only inside one section.

### What a retry costs

`cargo bench -p mirrorbridge-orchestrator --bench retry`. Before step S5 there was no such code, so there is no older value.

| Transition | Median ns | P95 ns | P99 ns | Max ns | Samples per run |
|---|---|---|---|---|---|
| Nothing is due while a start waits | 550 | 575 | 985 | 129,666 | 200,000 |
| Next deadline while a start waits (groups of 100) | 81 | 91 | 250 | 4,188 | 20,000 |
| Evidence of the stream while a start waits | 574 | 1,187 | 2,706 | 248,264 | 200,000 |
| A failure plans the next start | 589 | 611 | 1,050 | 342,162 | 200,000 |
| The same failure comes again | 568 | 611 | 968 | 172,553 | 200,000 |
| An automatic start | 932 | 953 | 1,626 | 993,953 | 200,000 |
| A failure of an older connection | 190 | 201 | 211 | 78,900 | 200,000 |
| The user retries while a start waits | 593 | 719 | 748 | 67,404 | 200,000 |
| A failure with a hint of 60 s | 586 | 702 | 1,140 | 281,652 | 200,000 |
| The locked phone refuses for the second time | 604 | 629 | 1,083 | 195,586 | 200,000 |
| The last failure of the cycle begins the cooldown | 607 | 646 | 1,002 | 241,308 | 200,000 |
| The first start after the cooldown | 922 | 952 | 1,620 | 118,439 | 200,000 |
| A failure with a full window | 519 | 539 | 876 | 129,484 | 200,000 |
| The proof after 30 s renews the budget | 627 | 749 | 1,080 | 647,798 | 200,000 |
| The old link closes | 648 | 742 | 1,354 | 562,370 | 200,000 |
| A stop while the old link closes | 510 | 539 | 949 | 295,139 | 200,000 |
| Heartbeat, release and `Disconnected` at once | 1,004 | 1,120 | 2,137 | 471,844 | 200,000 |
| Replay of a day, for each transition | 801 | 1,170 | 1,187 | 1,843 | 20 |

The day has 392,466 transitions, 266 starts of control and 267 of the stream, and a replay needs 305 to 316 ms. The mock and the virtual clock make that day, no phone does.

### What everything else costs since then

| Operation | `main`, median ns | S5, median ns | S5, P95 ns | `main`, P99 ns | S5, P99 ns | S5, max ns | Samples per run |
|---|---|---|---|---|---|---|---|
| Transition: time only | 450 | 566 | 775 | 663 | 1,101 | 120,693 | 200,000 |
| Transition: a new frame | 481 | 604 | 620 | 855 | 1,040 | 159,969 | 200,000 |
| Transition: a command is dispatched | 545 | 659 | 678 | 1,100 | 1,068 | 141,256 | 200,000 |
| Transition: a stale event | 185 | 229 | 230 | 276 | 248 | 139,913 | 200,000 |
| Geometry: a change closes input | 500 | 620 | 639 | 786 | 796 | 189,798 | 200,000 |
| Cleanup: a release returned | 479 | 609 | 623 | 576 | 1,118 | 1,729,471 | 200,000 |
| Event snapshot with three events | 577 | 707 | 732 | 742 | 1,280 | 609,474 | 200,000 |
| Next deadline (groups of 100) | 55 | 85 | 86 | 95 | 247 | 1,598 | 20,000 |
| Liveness evaluation (groups of 100) | 9 | 10 | 10 | 10 | 15 | 660 | 20,000 |
| Admission of a command | 50 | 52 | 54 | 83 | 96 | 63,647 | 200,000 |
| Liveness: a slow probe closes input | 757 | 951 | 971 | 914 | 1,687 | 104,127 | 200,000 |
| Pipeline: the decoder fails and input closes | 521 | 641 | 662 | 968 | 1,068 | 114,100 | 200,000 |
| Catch-up after a loop that stood still for 60 s | 1,400 | 1,761 | 1,793 | 2,515 | 3,072 | 238,977 | 200,000 |
| Queue: a command goes straight out | 733 | 859 | 895 | 1,213 | 1,559 | 169,980 | 200,000 |
| Queue: the first of 64 is sent | 1,673 | 1,928 | 1,974 | 2,907 | 3,239 | 818,679 | 200,000 |
| Queue: input closes with 64 commands | 1,905 | 2,031 | 2,096 | 2,841 | 3,272 | 464,767 | 200,000 |
| One hour with probes, for each event | 596 | 770 | 817 | 756 | 855 | 1,588 | 200 |
| Poll without any work | 357 | 379 | 410 | 496 | 577 | 59,906 | 100,000 |
| Batch with one event | 1,208 | 1,370 | 1,406 | 2,055 | 2,277 | 192,403 | 100,000 |
| Batch with many closing reasons | 7,583 | 9,103 | 14,060 | 27,570 | 31,465 | 1,202,573 | 10,000 |
| Send a command and start it | 3,124 | 3,474 | 4,036 | 6,804 | 7,021 | 127,261 | 10,000 |
| Send UserStop during a command: start the release | 3,993 | 4,606 | 6,303 | 8,336 | 9,589 | 100,831 | 10,000 |
| Heartbeat: a whole good one, 3 polls | 6,301 | 7,322 | 9,393 | 14,118 | 24,879 | 127,861 | 10,000 |
| Heartbeat: the third failure in a row | 6,600 | 7,404 | 13,660 | 29,230 | 32,215 | 208,289 | 10,000 |
| Full inbox and full queue: one poll | 22,681 | 24,790 | 40,322 | 49,282 | 56,367 | 301,083 | 2,000 |

- **One transition is about 0.1 to 0.2 µs slower.** Over the 51 rows of the reducer the median of the ratios is 1.22 (1.00 to 1.55), over the 28 rows of the actor 1.12 (0.90 to 1.21). The highest ratio is the next deadline, 55 to 85 ns, because it compares more candidates.
- The likely reason of the rest is the larger state, which each transition copies `[ASSUMPTION]`.
- It was not optimized, because 0.2 µs is small next to a frame of 16.7 ms at 60 frames per second. Nothing here says how long a frame or a tap needs in a product.
- A maximum is mostly the scheduler of the machine. It says nothing about a real-time limit.

`benches/reducer.rs` had stopped in the middle since step S4, because a heartbeat became due together with a probe and the check of the bench expected one effect. No CI job runs the benches. The check is repaired, also in the copy of `main` that gave the values above, and so is the check of the catch-up, because a due reconnect now starts in the same transition.

### Memory and bounds

| Item | `main` | S5 |
|---|---|---|
| `State` | 2,128 bytes | 2,656 bytes |
| `Event` | 128 bytes | 144 bytes |
| `Effect` | 112 bytes | 112 bytes |
| Future of the actor with the ports of the bench | 6,144 bytes | 7,200 bytes |
| Result of the public retry status | None | 32 bytes |

The design expected about 260 more bytes of `State`. It is 528, and the future of the actor holds two states.

| Heap allocations | Allocations | Bytes |
|---|---|---|
| A failure plans a start, the same failure again, a hint, a second refusal of a locked phone, a cooldown begins, a full window, a renewed budget, nothing is due | 0 | 0 |
| A transition with an effect: an automatic start, a retry by the user, the first start after a cooldown, the old link closes, a stop while it closes | 1 | 448 |
| The retry state after a day | 0 | 0 |
| Poll of the actor: a failure plans a start | 8 | 4,360 |
| Poll of the actor: nothing is due while a start waits | 2 | 32 |
| Poll of the actor: the start begins | 10 | 4,784 |

The polls contain the allocations of the test rig. The peak during a replay of the day is 880 bytes above the start, without the recorded events, which belong to the caller. The allocations were counted with a throwaway allocator outside the repository, and no test checks them.

| Bound | Limit | Most that was found |
|---|---|---|
| Effects of one batch | 96 | 13. The sum over all rules is 37. |
| Events of one batch | 92 | 92, in a test |
| Requests and attempts for each side | 1 | 1 |
| Automatic starts in the window for each side | 5 entries in an array of fixed size | 5 |
| Results of one transition | 65 | Not searched again. Step S5 adds none. |

### After CR-52

Measured again on 2026-12-30 on another CPU, an Intel Xeon at 2.10 GHz, for the correction under Master Task 007.5.1 ([record](phase-1b3-s5-design.md#the-call-and-not-the-decision-cr-52)). "Before" is `7eb4061`, and "after" is `54fc537`, after the last change of the product code. Both ran alternately, five times each, and nothing else ran. Compare only the two columns with each other.

| Bench | Rows | Median of the ratios after / before | Lowest and highest ratio |
|---|---|---|---|
| `retry` | 18 | 1.02 | 0.79 and 1.28 |
| `reducer` | 51 | 1.01 | 0.79 and 1.27 |
| `actor` | 28 | 1.00 | 0.82 and 1.12 |

**No change can be shown.** The machine ran at two speeds, about 25 percent apart, and changed between them during the runs, also within one version: "the first start after the cooldown" has 608 to 860 ns before and 611 to 785 ns after. A cost below that would not be visible here.

| Operation | Before, median ns | After, median ns | Before, P99 ns | After, P99 ns |
|---|---|---|---|---|
| Transition: time only | 500 | 512 | 695 | 725 |
| A failure plans the next start | 416 | 517 | 545 | 757 |
| An automatic start | 626 | 795 | 821 | 1,060 |
| The old link closes | 539 | 448 | 612 | 635 |
| A stop while the old link closes | 427 | 356 | 470 | 505 |
| Replay of a day, for each transition | 579 | 658 | 652 | 723 |
| Poll without any work | 362 | 359 | 514 | 482 |
| Batch with one event | 1,269 | 1,272 | 1,726 | 1,690 |
| Full inbox and full queue: one poll | 21,565 | 22,196 | 37,910 | 43,401 |

| Item | Before | After |
|---|---|---|
| `State`, `Event`, `Effect` | 2,656, 144 and 112 bytes | The same |
| Future of the actor with the ports of the bench | 7,200 bytes | The same |
| Heap allocations of the transitions and polls in the table above | As there | The same, number and bytes |
| Transitions, starts of control and of the stream in the replay of a day | 392,466, 266 and 267 | The same |
| Events of one batch, limit 92 | 85 | 86, forced in a test |
| Answers of the actor that wait for one turn | 2 | 3 |
| Kinds of effects, candidates for the next deadline, counters, size of the inbox | As above | The same |

The new flag of the schedule and the time of a call fit into bytes that were unused before.

## Step S6: the recovery

Measured on 2026-12-31 on an Intel Xeon at 2.10 GHz with 4 cores (shared cloud VM, Linux, `bench` profile). `main` (`cd7a3fa`) and the branch of step S6 ran alternately, five times each, and nothing else ran. Each value is the median of the five runs, and "Max" the highest value of all. **It is no latency on Windows, none of an iPhone and none of a network.** The other sections come from other CPUs, so compare only inside one section.

### What the recovery costs

`cargo bench -p mirrorbridge-orchestrator --bench recovery`. Before step S6 there was no such code, so there is no older value.

| Transition | Median ns | P95 ns | P99 ns | Max ns | Samples per run |
|---|---|---|---|---|---|
| A result is unknown | 708 | 1,069 | 1,426 | 124,743 | 200,000 |
| Nothing is due in doubt | 625 | 655 | 1,076 | 98,405 | 200,000 |
| Next deadline in doubt (groups of 100) | 84 | 92 | 190 | 43,216 | 20,000 |
| What the window shows (groups of 100) | 23 | 23 | 26 | 2,805 | 20,000 |
| The end of another operation | 690 | 719 | 1,176 | 214,881 | 200,000 |
| A: the end is reported | 722 | 758 | 1,240 | 172,746 | 200,000 |
| B: the time is over | 1,002 | 1,042 | 1,655 | 104,198 | 200,000 |
| C: the user is asked | 1,003 | 1,040 | 1,638 | 536,689 | 200,000 |
| C: the user answers | 667 | 697 | 993 | 279,958 | 200,000 |
| An answer that is used up | 228 | 233 | 263 | 121,415 | 200,000 |
| The check ends the doubt | 729 | 743 | 1,052 | 184,588 | 200,000 |

An hour in which nobody answers has 3,600 effects, one check for each second, and no new question. A replay of it needs 140 to 143 ms together with the world of the tests.

### What everything else costs since then

| Bench | Rows | Median of the ratios S6 / `main` | Lowest and highest ratio |
|---|---|---|---|
| `retry` | 18 | 1.05 | 1.02 and 1.09 |
| `reducer` | 51 | 1.04 | 0.67 and 1.16 |
| `actor` | 28 | 1.02 | 0.96 and 1.08 |

| Operation | `main`, median ns | S6, median ns | S6, P95 ns | `main`, P99 ns | S6, P99 ns | S6, max ns | Samples per run |
|---|---|---|---|---|---|---|---|
| Transition: time only | 591 | 618 | 638 | 999 | 1,073 | 334,790 | 200,000 |
| Transition: a new frame | 633 | 656 | 696 | 1,086 | 1,193 | 692,970 | 200,000 |
| Transition: a command is dispatched | 692 | 705 | 740 | 1,169 | 1,330 | 132,754 | 200,000 |
| Transition: a stale event | 245 | 251 | 260 | 318 | 360 | 261,699 | 200,000 |
| Cleanup: a release returned | 624 | 660 | 766 | 1,039 | 1,278 | 2,106,339 | 200,000 |
| Event snapshot with three events | 720 | 747 | 785 | 1,266 | 1,395 | 219,774 | 200,000 |
| Next deadline (groups of 100) | 97 | 84 | 97 | 206 | 193 | 8,875 | 20,000 |
| Admission of a command | 59 | 60 | 62 | 92 | 97 | 171,150 | 200,000 |
| Queue: a command goes straight out | 855 | 888 | 935 | 985 | 1,677 | 590,188 | 200,000 |
| One hour with probes, for each event | 787 | 839 | 923 | 814 | 957 | 1,131 | 200 |
| An automatic start | 967 | 998 | 1,034 | 1,618 | 1,731 | 157,352 | 200,000 |
| A failure plans the next start | 634 | 671 | 700 | 782 | 1,081 | 1,314,531 | 200,000 |
| Poll without any work | 438 | 432 | 576 | 500 | 665 | 123,699 | 100,000 |
| Batch with one event | 1,552 | 1,557 | 2,310 | 2,528 | 2,779 | 157,503 | 100,000 |
| Batch with many closing reasons | 9,353 | 10,114 | 12,729 | 22,353 | 23,885 | 232,773 | 10,000 |
| Send a command and start it | 3,649 | 3,797 | 4,248 | 5,708 | 9,145 | 40,739 | 10,000 |
| Send UserStop during a command: start the release | 4,813 | 4,852 | 6,461 | 11,703 | 11,244 | 83,817 | 10,000 |
| Heartbeat: a whole good one, 3 polls | 7,751 | 8,122 | 10,080 | 20,247 | 22,934 | 339,228 | 10,000 |
| Full inbox and full queue: one poll | 26,440 | 26,893 | 35,927 | 43,083 | 46,778 | 127,521 | 2,000 |

- **One transition is about 0.02 to 0.04 µs slower.** The highest ratio is 1.16, for a command that waits behind 63 others. The next deadline is a little faster, which nobody planned.
- **That is close to the noise.** Between the five runs of the same code, the median of a row differs by 3 to 4 percent, and in single rows by more than 30. The machine is shared. But nearly all rows moved in the same direction, so the cost is probably real. The likely reason is the larger state, which each transition copies `[ASSUMPTION]`.
- **The 99th percentile rose more:** the median of its ratios is 1.08, and the highest is 1.71 (a heartbeat begins its call). Within one version it jumps between two levels, for example 937 and 1,872 ns for a command that goes straight out, so a part of that is noise. A maximum is mostly the scheduler of the machine and says nothing about a real-time limit.

### Memory and bounds of step S6

| Item | `main` | S6 |
|---|---|---|
| `State` | 2,656 bytes | 2,912 bytes |
| `Event` | 144 bytes | 144 bytes |
| `Effect` | 112 bytes | 128 bytes |
| Future of the actor with the ports of the bench | 7,216 bytes | 7,760 bytes |
| `RecoveryStatus`, `RecoveryQuestion` and `RecoveryConfirmation` | None | 144, 128 and 144 bytes |

| Heap allocations | Allocations | Bytes |
|---|---|---|
| Nothing is due in doubt, the end of another operation, an answer that is used up, reading the status | 0 | 0 |
| A transition with an effect: the end is reported, the rebuild, the question, the answer, the last check | 1 | 512 |
| A result is unknown | 2 | 552 |

The allocations were counted with a throwaway allocator outside the repository, and no test checks them. The one of 512 bytes is the list of the effects, which had 448 bytes before.

| Bound | Limit | Most that was found |
|---|---|---|
| Events in the inbox | 82. It was 79, and each of the three sessions has one more place for the answer of the user. | 82, in a test |
| Events of one batch | 92 | 89. 90 since [CR-70](phase-1b3-corrections.md#cr-70-a-report-of-the-link-that-the-user-leaves), with the last report of a link that was closed. |
| Doubts, obligations, questions and answers in work | One each | One each |
| Deadlines of the recovery | 2 | 2 |
