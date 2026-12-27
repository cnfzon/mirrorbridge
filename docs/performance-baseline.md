# Performance baseline

CPU time of the orchestrator core, measured on 2026-12-27 on the branch of P1B-3, step S2. It is a reference to notice regressions. **It is not the latency of a tap or of the picture**, which needs a phone, a network and the adapters of later phases, and it is no result of the Windows target PC.

| | |
|---|---|
| Command | `cargo bench -p mirrorbridge-orchestrator --bench reducer` |
| Machine | Shared cloud VM, 4 cores, Intel Xeon at 2.30 GHz, Linux |
| Compiler and profile | rustc 1.100.1, `bench` profile (optimized) |
| Method | Two clock readings around one call. The clock itself costs about 35 ns, which is not subtracted. |
| Runs | S1 and S2 alternated, five times each. Each value is the median of the five runs, and "Max" the highest value of all. |
| Not measured | Windows, other CPUs, an executor, any I/O |

| Operation | S1 median ns | Median ns | P95 ns | P99 ns | Max ns | Samples per run |
|---|---|---|---|---|---|---|
| Reading the clock | 36 | 35 | 42 | 47 | 69883 | 200000 |
| Session derivation (groups of 100) | 4 | 4 | 4 | 5 | 1103 | 20000 |
| Gate evaluation (groups of 100) | 4 | 3 | 4 | 4 | 407 | 20000 |
| Admission of a command | 84 | 80 | 99 | 117 | 139386 | 200000 |
| Transition: time only | 478 | 479 | 701 | 839 | 3827951 | 200000 |
| Transition: a new frame | 536 | 589 | 753 | 897 | 280754 | 200000 |
| Transition: a command is dispatched | 625 | 759 | 896 | 1148 | 1748067 | 200000 |
| Transition: a stale event | 159 | 214 | 269 | 309 | 207858 | 200000 |
| Geometry: a change closes input | 568 | 714 | 835 | 1079 | 224323 | 200000 |
| Cleanup: a release returned | 527 | 669 | 794 | 1049 | 610659 | 200000 |
| Geometry: the acknowledgement asks for the second reading | 562 | 670 | 830 | 1089 | 731238 | 200000 |
| Geometry: the second reading commits | 616 | 701 | 863 | 1116 | 1691317 | 200000 |
| Event snapshot without news | 620 | 715 | 830 | 1135 | 175353 | 200000 |
| Event snapshot with three events | 686 | 788 | 937 | 1270 | 182213 | 200000 |
| Next deadline (groups of 100) | 80 | 91 | 108 | 235 | 13818 | 20000 |
| Liveness evaluation (groups of 100) | 16 | 15 | 18 | 20 | 1369 | 20000 |
| Probe: the next one is requested | 888 | 1032 | 1194 | 1504 | 282910 | 200000 |
| Probe: it was sent | 585 | 663 | 758 | 967 | 335370 | 200000 |
| Probe: it was answered | 580 | 636 | 825 | 1083 | 3239307 | 200000 |
| Probe: an answer of an old epoch | 164 | 204 | 241 | 290 | 2035222 | 200000 |
| Probe: an answer arrives twice | 550 | 625 | 746 | 931 | 568462 | 200000 |
| Liveness: a slow probe closes input | 939 | 1074 | 1254 | 1661 | 1112077 | 200000 |
| Liveness: the second fast probe opens input | 546 | 656 | 787 | 955 | 3016242 | 200000 |
| Pipeline: the decoder fails and input closes | 607 | 588 | 816 | 1009 | 713827 | 200000 |
| Catch-up after a loop that stood still for 60 s | 1660 | 1985 | 2319 | 3379 | 821413 | 200000 |
| Replay: 12711 events, for each event | 593 | 731 | 774 | 796 | 936 | 500 |
| One hour with probes: 28800 events, for each event | 667 | 850 | 896 | 906 | 1768 | 200 |
| Queue: a command goes straight out | — | 1079 | 1378 | 2000 | 376214 | 200000 |
| Queue: a command waits behind 0 | — | 947 | 1101 | 1394 | 2750416 | 200000 |
| Queue: a command waits behind 63 | — | 2342 | 2801 | 3817 | 3017022 | 200000 |
| Queue: a full queue refuses a command | — | 2816 | 3364 | 5366 | 2959056 | 200000 |
| Queue: 1 command waits and nothing is due | — | 710 | 876 | 1038 | 284867 | 200000 |
| Queue: the first of 1 is sent | — | 1354 | 1565 | 1981 | 224984 | 200000 |
| Queue: 64 commands wait and nothing is due | — | 1832 | 2186 | 3137 | 4399575 | 200000 |
| Queue: the first of 64 is sent | — | 2568 | 2953 | 3876 | 628104 | 200000 |
| Queue: relative movements are added | — | 941 | 1104 | 1356 | 3124480 | 200000 |
| Queue: scrolls are added | — | 977 | 1160 | 1450 | 343870 | 200000 |
| Queue: the newest position stays | — | 1109 | 1293 | 1823 | 1948875 | 200000 |
| Queue: 1 command expires | — | 1153 | 1427 | 1865 | 224520 | 200000 |
| Queue: 64 commands expire | — | 27228 | 33521 | 47841 | 3382006 | 200000 |
| Queue: input closes with 64 commands | — | 2515 | 2980 | 3730 | 1922366 | 200000 |
| Queue: a lost end closes input | — | 3615 | 4181 | 8067 | 813315 | 200000 |
| D4: a tap asks for a probe and waits | — | 1049 | 1248 | 1802 | 435433 | 200000 |
| D4: another tap waits for the same probe | — | 1143 | 1401 | 1860 | 183153 | 200000 |
| D4: the answer sends the tap | — | 900 | 1087 | 1478 | 144258 | 200000 |
| A mouse with 1,000 Hz: 142259 events, for each event | — | 855 | 922 | 952 | 1099 | 50 |

- The column "S1" is `main` at `d9ff262`, measured in the same minutes on the same machine.
- **The machine was noisy, probably because of other guests.** The medians of the same row differ by up to a factor of 2 between two runs, and all values are about twice as high as in the baseline of S1. Compare only the columns of this table with each other, and read a difference below 30% as noise.
- An ordinary transition costs up to about 140 ns more than in S1 in most rows, and a replay 140 to 180 ns more for each event. The state is 208 bytes larger, and every transition looks at the queue.
- Everything that depends on the number of waiting commands grows with it. The worst case is 64 commands that expire one after the other: about 27 µs. This time grows with the square of the number, which cannot exceed 64.
- "A mouse with 1,000 Hz" is one minute of virtual time with 60,000 movements, which became 7,200 commands: exactly 120 for each second.
- The first three rows are the time of one operation. Derivation, gate, next deadline and liveness are too fast for one measurement, so a sample is the mean of 100 calls. A replay sample is the mean of all events of the trace. The maxima include interruptions by the operating system and by other machines on the same host. They say nothing about the reducer.

## Memory

| Item | Value |
|---|---|
| `State`, `Event`, `Effect` | 1,920, 112 and 112 bytes (S1: 1,712, 112 and 112) |
| One waiting command | 160 bytes, plus its text or contacts |
| Full queue | 10,240 bytes, and at most 65,536 bytes of text and contacts |
| Two states during a transition, both with a full queue | Below 200 KiB, including spare capacity and the results |
| Effects of one transition | At most 16 by contract. A transition contains at most one request for a probe and one dispatch. |
| Results of one transition | At most 65 |
| Probes in the state | 1 requested, 4 unanswered, 1 answered |

Heap allocations of one transition:

| Transition | Allocations | Bytes |
|---|---|---|
| Without effects, gestures and commands | 0 | 0 |
| With effects | 1 | 448 |
| A command goes straight out | 4 | 1,472 |
| 64 commands wait and nothing is due | 1 | 10,240 |
| The first of 64 is sent | 4 | 11,072 |
| A command waits behind 63 | 2 | 30,240 |
| 64 commands expire | 6 | 18,176 |
| Input closes with 64 commands | 3 | 14,784 |

A pressed button, finger or key needs one more, and so does each waiting text or list of contacts, because a transition copies the state. `admit()` and `next_deadline()` need none.

The allocations were counted with a throwaway allocator outside the repository. No test checks them. The limits of the queue, the results, the effects and the state are checked by the property tests.
