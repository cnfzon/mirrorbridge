# ADR-0008: Keep the doubt after an unknown operation across process restarts

- Status: Proposed
- Date: 2026-12-26
- Classification: Software defect in the contract

Not approved. On 2026-12-26 the maintainer decided to keep this record proposed and asked for the design below. Nothing in it may be implemented before the maintainer accepts it. The application cannot recover a doubt across processes today.

## Original requirement

An `Unknown` command puts control in doubt, and only paths A, B and C of [ADR-0004](0004-control-contract-amendments.md) end the doubt. The doubt belongs to the phone and not to the connection. The maintainer ruled that it also survives the end of a session. A successful reconnect or a wait never ends it.

## Evidence of the conflict

The doubt exists only in the memory of the process. The next start knows nothing about it, and an old operation could still run on the phone. After a crash we also cannot tell whether a command was running. No reliable device identity exists (SR-13), so a stored doubt cannot be tied to one phone.

| Situation | What the next start knows today | With this proposal |
|---|---|---|
| Session restart in the same process | The doubt, in memory | The same |
| Normal application restart | Nothing | Doubt kept if there was one |
| Unexpected crash | Nothing, not even that a command was running | Treated as a doubt if control was in use |
| Windows reboot | Nothing. Windows may end the application without a teardown. | As a normal restart if the teardown finished, otherwise as a crash |
| Power loss | Nothing | As a crash, if the marker reached the disk. See "Atomic update". |
| Marker cannot be written | — | Control stays closed. Mirroring works. |
| Marker damaged | — | Treated as a doubt |
| Device identity missing | The doubt has no usable device | Affects every device |
| Several iPhones | — | One doubt closes control for all of them |
| Backend replaced | The doubt, in memory | Doubt kept. Only path C remains. |
| Second instance of the application | Nothing about the first one | Control is refused there |

## Proposed change

### 1. Marker

The application keeps one small local file. It is the only persisted state.

| Field | Purpose |
|---|---|
| Format version | An unknown version counts as a doubt |
| Counter | Shows which of two copies is newer |
| State: `Clean`, `Open` or `InDoubt` | See point 2 |
| Backend kind | Path B is possible only with the same backend |
| Checksum | Finds a damaged or half-written copy |

It never holds text input, clipboard contents, key usage, pointer coordinates, gesture paths, screen contents, credentials, device identifiers, addresses, times of use or commands.

### 2. States

| Change | When |
|---|---|
| → `Open` | Written **before** control accepts its first command in a session |
| → `InDoubt` | A doubt begins |
| → `Open` | The doubt ended through path A, B or C, and control continues |
| → `Clean` | The teardown ended without a doubt |

Only the change to `Open` delays the user, once in each session. It is never written for each command.

### 3. Atomic update

Replacing a file through a rename is **not** used. Microsoft documents `MOVEFILE_WRITE_THROUGH` as returning only after the move happened on the disk ([MoveFileEx](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-movefileexa)), but a moderator of Microsoft Q&A [found no documented guarantee](https://learn.microsoft.com/en-us/answers/questions/6057938/supported-non-administrative-ntfs-namespace-durabi) that the new name survives a power loss. After such a loss, an old `Clean` could come back.

- The file is created once with its final size and holds two copies. It is never renamed, grown or shortened.
- A write goes to the older copy with the next counter value, and is flushed with [`FlushFileBuffers`](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-flushfilebuffers).
- Control accepts commands only after the flush of `Open` succeeded.
- A drive can still lose data that it reported as written. `[VERIFY_ON_DEVICE]`

### 4. Reading at the start

The start counts as clean only if **both** copies are intact and the newer one says `Clean`. Everything else is a doubt about every device: `Open`, `InDoubt`, one damaged copy, an unknown version, a read error.

| Interrupted write | Copies afterwards | Result |
|---|---|---|
| `Clean` to `Open` | Old `Clean`, damaged | Doubt. Too careful, because no command was accepted yet. |
| `Open` to `InDoubt` | Old `Open`, damaged | Doubt |
| `Open` to `Clean` | Old `Open`, damaged | Doubt. Too careful. |

A missing file is a doubt if the settings of the application exist. If neither exists, this is the first use. The file is therefore created before control can be turned on.

### 5. Recovery and confirmation

- Control stays closed, and mirroring works from the first moment.
- Path A is impossible, because its events belonged to the old connection. Path B needs the same backend and `Verified` isolation. No backend has that today, so path C is the normal way.
- For path C the user first confirms the target device. The application then says that it did not end normally while control was in use, and asks the user to check that nothing on the phone is moving or pressed. `release_all()` and the checks of ADR-0004 follow.
- The longest duration of the old command is not stored. The wait of path C uses the longest allowed gesture and its timeout, counted from the start of the application.
- With several iPhones, the user has to confirm the one that was controlled last. The application cannot check this answer. Until SR-13 is solved, the text must say so.

### 6. Device identity

The marker does not name a device. If SR-13 later gives a reliable identity, a random reference that means nothing outside this PC could limit the doubt to one phone. That needs its own record and a privacy review.

### 7. Instances

An exclusive lock on the file allows control in only one instance. Windows releases the lock when a process ends, but [not at a guaranteed time](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-lockfileex). A start that finds the lock taken keeps control closed and may try again for a limited time.

### 8. Storage and cleanup

- One file with a fixed size, in the local, not synchronized application data of the Windows user. It has no history and never grows.
- It has no expiry, because time never ends a doubt.
- Uninstalling removes it. Diagnostic reports contain only its state.

### 9. Boundaries

The application does the I/O. The reducer receives the state with the start event and asks for a write through an effect. It stays free of I/O.

## Privacy impact

The file shows that control was in use when the application last ended, and with which kind of backend. It shows nothing about the phone, its content or the input.

## Compatibility impact

It adds local storage, which the project does not have yet, and a new input of the start event. After every crash during a control session, the user has to confirm the state of the phone, even if nothing was running. Mirror-only use is not affected.

## Alternatives considered

- **Store nothing and document the gap.** This is the state today. Simple, but a crash removes a safety restriction.
- **Treat every start as a doubt.** Needs no storage, but asks the user at every start, who will then confirm without looking.
- **Record every command before it is sent.** More exact, but adds a durable write to the input path and stores activity data.
- **Wait for the longest gesture after a start.** Rejected by ADR-0004, because time proves nothing.
- **Write a new file and rename it.** The usual way, but without a documented guarantee after a power loss.
- **Store a device identifier.** Would limit the doubt to one phone, but conflicts with the privacy rules and needs SR-13 first.

## Open questions

- Does a flushed write survive a power loss on common drives? Needs a test on real hardware. `[VERIFY_ON_DEVICE]`
- Two Windows users of the same PC have separate files. Should a doubt of one user close control for the other?
- Is a question after every crash acceptable in daily use? P4A can measure how often it appears.

## Required regression tests

All are `UNVERIFIED`. The last one needs hardware.

| Situation | Expected |
|---|---|
| Exit without a doubt, then start | No doubt |
| Exit with a doubt, then start | Input closed until path B or C is complete |
| Process ended at every step of every write | Never clean while a command could be running |
| Each copy damaged, cut off, or of an unknown version | Doubt |
| File missing, with and without settings | Doubt; first use |
| Write or flush fails | Control closed, mirroring works |
| Second instance | Control refused there |
| Other phone, or no identity, after a doubt | Control closed for it too |
| Backend replaced after a doubt | Only path C is offered |
| File after a run with known secrets | Contains only the fields of point 1 |
| Power cut after the flush of `Open`, on real drives | Doubt after the next start |
