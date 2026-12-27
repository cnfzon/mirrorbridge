# Performance baseline

CPU time of the orchestrator. The first two sections are the core at step S2, and the [last one](#actor) is the actor of step S3. The core was measured on 2026-12-27 on the branch of P1B-3, step S2, after the fixes of the [external review](phase-1b3-s2-design.md#15-external-review-of-2026-12-27). It is a reference to notice regressions. **It is not the latency of a tap or of the picture**, which needs a phone, a network and the adapters of later phases, and it is no result of the Windows target PC.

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

Step S3, measured on 2026-12-27 at `57cde12` on the same kind of machine: `cargo bench -p mirrorbridge-orchestrator --bench actor`. One run. The mock answers at once and the ports do nothing, so this is the cost of the actor alone. **It is no latency on Windows and none of an iPhone.**

| Operation | Median ns | P95 ns | P99 ns | Max ns | Samples |
|---|---|---|---|---|---|
| Reading the clock | 35 | 40 | 45 | 36,520 | 100,000 |
| Poll without any work | 402 | 471 | 676 | 71,710 | 100,000 |
| Batch with one event | 1,091 | 1,562 | 5,035 | 158,032 | 100,000 |
| Batch with 6 events | 2,013 | 3,551 | 7,913 | 2,118,239 | 100,000 |
| Batch with many closing reasons | 8,461 | 11,045 | 25,509 | 131,506 | 10,000 |
| Send a command and start it | 3,234 | 3,929 | 8,574 | 51,393 | 10,000 |
| The command ends, and the reducer hears it | 1,763 | 2,296 | 5,911 | 47,548 | 10,000 |
| Send a lock: drop the future, start the release | 4,190 | 7,114 | 11,431 | 129,694 | 10,000 |
| The grace time ends | 5,473 | 10,264 | 22,907 | 69,936 | 10,000 |
| Send a lost input: request and start the release | 2,101 | 2,772 | 4,212 | 292,456 | 10,000 |
| Send UserStop during a command: start the release | 4,203 | 10,036 | 15,428 | 61,357 | 10,000 |
| A tap that needs a new probe | 3,462 | 4,542 | 9,639 | 113,685 | 10,000 |
| Full inbox: refuse a tap | 71 | 75 | 78 | 19,438 | 100,000 |
| Full inbox: refuse an end that is lost already | 106 | 111 | 117 | 23,778 | 100,000 |
| Reject an event of an old stream | 55 | 59 | 63 | 39,064 | 100,000 |
| Full inbox and full queue: one poll | 26,192 | 39,293 | 69,374 | 235,325 | 2,000 |
| Read a snapshot of the event channel | 62 | 70 | 82 | 41,659 | 100,000 |

- "Full inbox and full queue" is the longest poll: 8 turns, and 64 commands wait in the queue. Then the actor returns and wakes itself.
- One batch with six events costs about as much as two single ones, because it is one transition.
- 600 s of virtual time with a busy user, 133,681 polls and 56,885 commands, took 392 ms: 2,936 ns for each poll.
- The maxima include interruptions by the operating system and other machines on the same host.

### Memory of the actor

| Item | Value |
|---|---|
| `State`, `Event`, `Effect`, `CommandEnvelope` | 1,920, 112, 112 and 128 bytes |
| Future of the actor, with the ports of the benchmark | 5,728 bytes |
| Largest batch | 92 events and 96 effects by contract. The search found 21 effects at most. |
| Peak with three texts of 64 KiB: one running, one in the queue, one in the inbox | 262,433 bytes above the running one |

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
