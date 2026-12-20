# GUI toolkit feasibility

The GUI amendment requires a Rattle feasibility evaluation before a toolkit is chosen. This is that evaluation. It lays out the options and what was checked. The choice belongs to the project owner; see [Decision needed](#decision-needed).

## What was evaluated

- Rattle at commit `3237c1496bb7566637d2bacf51c67d8c984d4e56`, the commit in `RATTLE_COMMIT`, with a clean tree. Library sources, `docs/REFERENCE.md`, `docs/THREAT_MODEL_DETAILS.md` and `compiler/backend/abi/ffi/README.md` were read. Paths below are in the Rattle checkout unless they start with `crates/`.
- Amber's existing foreign code: `crates/daemon/BUILD.bazel`, `crates/daemon/src/{sqlite,zstd,mounting,control}.rt`, `crates/mountshim/mount.c`, `crates/native/sqlite_shim.c`.
- One x86-64 Linux machine: which toolkits have development files, and which display session runs.

Nothing was built or run for this document. Every claim about what an option would take is from reading sources, not from a prototype. The amendment's requirements are taken from the request for this evaluation, not from spec text: a native graphical interface for workspace overview, activity timeline, session review, file history and diff, and three-way conflict resolution; the GUI talks to the daemon only over a versioned local client protocol; no new language or GUI dependency enters the trusted computing base without the owner's decision.

## What Rattle offers

### Standard library

| Need | Status | Where |
|---|---|---|
| Threads, locks | Present: `spawn`, `spawn_detached`, scoped threads, `Mutex`, `Condvar`, `RwLock`, `Arc`. No channel type. | `library/std/src/thread.rt`, `sync.rt` |
| Clocks, timers | Present: `sleep`, `Instant`, `SystemTime`; `timerfd_create`, `timerfd_settime`, `nanosleep`. | `thread/sleeping.rt`, `time/`, `os/linux.rt` |
| TCP | Present: `TcpListener` (`bind`, `accept`, `incoming`, `set_nonblocking`), `TcpStream`. Also `UdpSocket`. | `net/tcp.rt`, `net/udp.rt` |
| Unix sockets | Present: `UnixStream` (`connect`, `pair`), `UnixListener`, `UnixDatagram`; raw `getsockopt_peercred`. | `os/unix/net.rt`, `os/linux.rt` |
| `poll`, `epoll` | Present: `poll`, `ppoll`, `select`, `epoll_create1`, `epoll_ctl_add`/`mod`/`del`, `epoll_wait`, `eventfd2`, `inotify_*`. No contract says that `poll` answers for each entry. | `os/linux.rt`, `library/std/README.md` |
| Pipes | Present: `pipe2`, `splice`, `tee`. | `os/linux.rt` |
| Shared memory | Partial: `memfd_create`, `ftruncate`, `fcntl_add_seals`. No `mmap`: "`os::linux` has only some system calls, and not `mmap`, `mprotect`, `sigaltstack` or `io_uring`". A memfd can be filled with `pwrite64`, not mapped. | `os/linux.rt`, `docs/REFERENCE.md:521` |
| Passing a descriptor | Absent, both ways: "There is no control data, so no descriptor can be passed. Linux drops any that the peer sends." | `io/messages.rt:4-6` |
| Starting a process | Absent. `process.rt` has `exit`, `id`, `abort` and `ExitCode`. The reference says the library "can't start a process". No `execve`, `fork`, `clone` or `wait` in `os/linux.rt` or `logic/linux`. | `process.rt`, `docs/REFERENCE.md:521` |
| Dynamic loading | Absent. No `dlopen`; `#[link]` is refused. Foreign code is linked at build time through `cc_deps`. | `docs/REFERENCE.md:520` |
| Terminal | Read-only. `ioctl_tcgets` (used by `IsTerminal`) and `ioctl_tiocgwinsz` exist. There is no `TCSETS`: the logic allows six `ioctl` commands, and none sets terminal modes. So no raw mode. | `io/terminal.rt`, `logic/linux/signatures/src/Commands.antt:49-54` |
| Signals | Present through `signalfd`, with no handlers: `Signals::new`, `wait`. Includes `SIGWINCH`, `SIGINT`, `SIGTERM`, `SIGHUP`. A program subscribes before it starts a thread, and the module warns that this fails in a process with foreign threads. | `signal.rt` |
| Randomness | Present: `getrandom`. | `os/linux.rt` |
| HTTP, JSON, HTML, fonts, text shaping, keymaps, D-Bus | Absent. A search of `library/` for these found nothing. `include_bytes!` is refused, so a font would be a Rattle constant. | `docs/REFERENCE.md:520` |

Only `core`, `alloc`, `os` and `std` can declare a system call (`compiler/resolve/src/headers/function.rt:583`, `error.rt:372`), and only one that the logic's table names. So Amber can't add `TCSETS`, `mmap`, `execve` or control data itself. Each is a request to Rattle, or a libc call behind a shim with an axiom.

### Foreign code

- **Declaration.** `unsafe extern "C" { safe fn name(..) -> ..; }`. A slice is a pointer and a length. C is built by `cc_library` and named in the binary's `cc_deps`. A proved binary lists each import under `axioms`. `amber` lists 22 today: 4 mount, 14 SQLite, 4 zstd.
- **An axiom is an import's contract, taken as a hypothesis.** No proof checks it. It "has to hold of every call, in every run and on any thread", and "a clause about state that foreign code keeps in its own statics is easily false". Amber's shims keep to numbers and byte slices and keep no pointer into the caller's memory.
- **Callbacks are expressible, and cost the verdict.** An `extern "C" fn` can be passed to C, and a closure as the address of a `&mut dyn FnMut`. But a program "that foreign code calls needs `proved = False`" (`docs/REFERENCE.md:523`), a verdict with axioms "refuses an `extern "C" fn`, any use of a pointer to one" (`compiler/backend/abi/ffi/README.md`), and an unproved build "guarantees nothing, and safe code in it can corrupt memory" (`docs/THREAT_MODEL_DETAILS.md:38`).
- **Import headers are limited in a verdict.** No function pointer or `dyn` in a header, and no contract about IO or locks. There is no `union`, so `GdkEvent`, `SDL_Event` or `XEvent` has to be decoded in C.
- **Ownership.** A C object is a raw pointer or an integer handle. Nothing checks reference counts, floating references, or which thread may touch an object.
- **Event loops coexist.** With foreign code, libc starts the process and each Rattle thread is a pthread. Rattle has no loop of its own, so a blocking call into a toolkit's loop from `main` is allowed. Foreign code runs on its caller's stack, with 100 KiB by default (`foreign_stack`); a toolkit's depth is unknown and would have to be measured.
- **The image is trusted whole.** The verdict trusts "libc and all other code in the image", and for a dynamic image "the loader and each shared object that it finds". On this machine `ldd` lists 63 objects for `libgtk-3`, 69 for `libgtk-4`, 43 for `libQt6Widgets`, 41 for `libSDL2`, 154 for `libwebkit2gtk-4.1` and 4 for `libwayland-client`, against 4 for `libsqlite3` and 3 for `libzstd`.
- **A binary with no `cc_deps` has no axioms and no libc.** The kernel starts it directly.

### This machine

This says only what could be tested here, not what users have.

- Session: Wayland under KWin (`WAYLAND_DISPLAY=wayland-0`), with XWayland (`DISPLAY=:1`). The compositor offers `wl_shm`, `xdg_wm_base`, `zxdg_decoration_manager_v1`, `wl_seat`, `wl_data_device_manager` and text input.
- Development files, so compilable here: GTK 3.24.49, WebKitGTK 4.1 (2.54.3), `wayland-client` 1.23.1, `xkbcommon`, `xcb`, `x11`, cairo, Pango 1.56.3, HarfBuzz, FreeType, fontconfig, ncurses 6.5, AT-SPI, D-Bus.
- Runtime libraries only, so not compilable here without installing packages: GTK 4 (`libgtk-4.so.1.1800.6`), Qt 6.8.2, SDL2.
- Browsers: Firefox and Chromium.

## Constraints on every option

- **The client protocol must not stall the mount.** The daemon serves the `control` socket one client at a time, between FUSE requests: "the mount waits while it is served" (`crates/daemon/src/control.rt`). A protocol on that socket inherits this. A GUI that pages through a timeline needs each request's work bounded, or its reads served by something other than the FUSE loop.
- **Clients render; Rattle decides.** Restore decisions stay in `amber_plan`, behind the protocol. Grouping, diff and merge stay in `amber_review`, and the protocol ships their results. Then every front end shows the same diff, and the daemon's proof boundary doesn't depend on the client.
- **The proof TCB is not the whole trust.** A reviewer trusts whatever draws the diff: a terminal, a browser or a toolkit. No option proves that.

## Options

### A. Terminal UI in pure Rattle

- **Needs.** Read and write on descriptors 0 and 1 (present), window size (present), `SIGWINCH` (present), `poll` (present), raw mode (absent).
- **A1, line mode.** Views redraw with escape sequences and commands end with Enter. Works at this commit with no foreign code.
- **A2, full screen with single keys.** Needs `TCSETS`: a wrapper from Rattle, or libc's `tcgetattr` and `tcsetattr` behind a shim of about 20 lines with two new axioms. A killed process leaves the terminal raw.
- **TCB.** A1 adds nothing. A2 adds two axioms to whichever binary holds them.
- **Fit.** Navigation and timeline fit. Side-by-side diff needs a wide terminal. Three-way resolution can pick a side per conflict, but std can't start `$EDITOR`, so hand edits need a built-in editor or a file written out with conflict marks. Keyboard-driven by nature. Line mode reads well in a screen reader; full-screen redraw is generally worse (not verified). It is not graphical.
- **Packaging.** Nothing new. Works over SSH.
- **Effort and risks.** Smallest. The risk is that it doesn't meet the amendment's wording.

### B. Local web UI in pure Rattle

- **Needs.** `TcpListener` (present), threads or `poll` (present), `getrandom` (present), a bounded HTTP/1.1 request parser and HTML escaping (to write, with contracts like the wire parser's), opening a browser (absent: print the URL).
- **Shape.** A separate `amber-ui` binary with no `cc_deps`: a protocol client on one side and an HTTP server on the other. The daemon parses no HTTP.
- **TCB.** No axioms. `net`, `thread` and `signal` are not on std's `unproved` list (`library/std/BUILD.bazel`), and its string entry is only `String::as_mut_vec`. `amber`, whose rule lists axioms for a verdict, already uses `format!` and `UnixListener`. So a proved build looks possible; that was not built. The browser is outside the TCB.
- **Language.** Pages are HTML and CSS written from Rattle string literals. Links, forms and tables need no JavaScript. JavaScript would add single-key shortcuts, updates without a reload and synchronized scrolling, and it would be a new language. `<meta refresh>` and CSS grid cover the last two partly.
- **Security.** A loopback port is reachable by every local user and, through the browser, by any web page. The `control` socket is mode `0600`; this is weaker. It needs `127.0.0.1` only, an ephemeral port, a per-run secret in the URL, an exact `Host` check, refusal of a mutating request with a foreign `Origin`, no CORS and a policy that forbids scripts and outside loads. The URL lands in browser history. Browsers don't open Unix sockets (general knowledge, not verified here).
- **Fit.** All five views are ordinary pages. Three-way resolution is a choice per conflict plus a text area. The browser supplies fonts, non-Latin text, zoom, search, selection and the accessibility tree. Keyboard use is Tab, Enter and `accesskey`. It is a browser tab, not a native window.
- **Native frame.** A second small process that embeds WebKitGTK and shows the same pages would give a window. It is a C program, not a shim, and its image has 154 shared objects, in a process that holds only the URL secret. Compilable here.
- **Packaging.** One static binary. Needs a browser, or a forwarded port.
- **Effort and risks.** Medium. The risks are the HTTP surface, names that aren't UTF-8 in URLs, and whether a browser counts as native.

### C. Native toolkit through a C shim, in a separate process

- **Needs.** Imports (present), callbacks for C1 (present in an unproved build only), the toolkit in `cc_deps`, and a `foreign_stack` sized for it.
- **Toolkits.** What each one forces, from general knowledge of the toolkits, not from a build. GTK 3 and GTK 4 are C and signal-driven: C1 or C3. Qt is C++: a C wrapper first, so C3 in effect. SDL polls for events and has no widgets or text: C2, with text from elsewhere. `libwayland-client` and `xcb` give a window and input only: C2, with cairo and Pango for text. `libwayland-client` does the descriptor passing that blocks D.
- **C1, callback binding.** Signal handlers are `extern "C" fn`s in Rattle. The GUI binary is `proved = False`. Each toolkit function used gets a written contract; an application of this size uses a few hundred (estimate, not measured). Reference counts, main-thread affinity and handler lifetimes can't be checked.
- **C2, canvas shim.** C owns the window, the handlers, an event queue and text drawing. Rattle calls about 10 to 15 functions over numbers and byte slices, as the SQLite shim does, so a verdict with axioms stays possible:

  ```rattle
  unsafe extern "C" {
      safe fn amber_ui_wait(event: &mut [u8], timeout_ms: i32) -> i32;
      safe fn amber_ui_measure(text: &[u8], size: u32) -> u32;
      safe fn amber_ui_present(display_list: &[u8]) -> i32;
  }
  ```

  Every widget, layout, focus rule and scroll view is then written in Rattle. Custom-drawn widgets are invisible to assistive technology unless the shim also exports an accessibility tree, which is a large addition.
- **C3, widget shim.** C builds real widgets and exposes a view model. The interface logic is then thousands of lines of C, which is not a narrow shim.
- **TCB.** The daemon's is unchanged if it validates every request. The GUI image trusts the toolkit and every object it loads. `Signals` can't be relied on beside the toolkit's threads.
- **Fit.** C1 and C3 get real widgets, input methods and toolkit accessibility. C2 gets none of that for free.
- **Packaging.** Links the system toolkit dynamically; one build per toolkit major version. The toolkit handles Wayland and X11.
- **Testable here.** C1 and C3 over GTK 3. C2 over `wayland-client` or `xcb` with cairo and Pango, or over GTK 3. GTK 4, Qt 6 and SDL2 have no development files on this machine.
- **Effort and risks.** Large in every shape. C1 gives up the verdict for unchecked contracts. C2 rebuilds a toolkit. C3 moves the GUI into C.

### D. Wayland wire protocol in pure Rattle

- **Needs.** A Unix stream to the compositor (present). Wire marshalling (to write; it resembles the FUSE parser). Descriptor passing (absent): `wl_shm.create_pool` sends one, `wl_keyboard.keymap` delivers one, and the clipboard's `wl_data_offer.receive` and `wl_data_source.send` carry one each (`type="fd"` in `/usr/share/wayland/wayland.xml`). `mmap` (absent; `pwrite64` into a memfd substitutes, at a copy per frame). An xkb keymap compiler (to write). Font discovery, parsing, rasterising and shaping (to write), or a built-in bitmap font as a Rattle constant, which fails on non-Latin names.
- **Status.** Blocked at this commit by descriptor passing. A shim like the mount shim's receiver (two axioms) or a Rattle change would unblock it.
- **TCB.** No foreign code once unblocked, but the most new Rattle of any option, none of it small: fonts, keymaps, widgets, decorations where the compositor draws none.
- **Fit.** Accessibility would need AT-SPI over D-Bus, also to write; in practice there is none. Input methods, HiDPI and cursors are all manual. X11 sessions aren't covered. X11's core protocol through XWayland needs no descriptor passing, but has only server-side bitmap fonts; that was not examined further.
- **Packaging.** One static binary with no library to install, if Rattle gains descriptor passing. Wayland sessions only.
- **Effort and risks.** Largest, for the weakest accessibility.

### E. A GUI outside Rattle, as a protocol client

- **Needs.** Nothing from Rattle beyond the protocol.
- **TCB.** Unchanged, on two conditions: the daemon treats the client as untrusted input, and the client only renders.
- **Rules.** `AGENTS.md` says to write Amber in Rattle and bans Cargo, so this can't live in this repository as the rules stand. A separate repository is outside those words and inside the amendment's: it is a new language and a GUI dependency, and needs the owner's decision. Section 10 of the spec already lists a Swift host for FSKit as a v2 option where the platform demands one.
- **Fit.** Best: real widgets, toolkit accessibility, input methods, HiDPI.
- **Packaging.** Its own toolchain, build and releases. Protocol version negotiation handles skew.
- **Effort and risks.** Medium to write; a second toolchain to keep. Logic can drift into the client, and the protocol becomes a compatibility surface.

## Comparison

| | A1 line | A2 full screen | B web | C1 callbacks | C2 canvas | D Wayland wire | E outside |
|---|---|---|---|---|---|---|---|
| Writable in Rattle at this commit | Yes | No: `TCSETS` | Yes | Yes | Yes | No: descriptor passing | Not Rattle |
| New axioms | 0 | 2 | 0 | Hundreds | 10–15 | 0, or 2 with a shim | 0 |
| UI binary can have a verdict | Yes | With axioms | Likely; not built | No | With axioms | Yes | No |
| Non-Rattle code added | None | C shim, or none with a Rattle wrapper | HTML, CSS | C shim | C shim | None, or a C shim | The whole client |
| Own graphical window | No | No | No (browser tab) | Yes | Yes | Yes | Yes |
| Accessibility | Good | Fair | Good (browser) | Good (toolkit) | None | None | Good (toolkit) |
| Side-by-side and three-way | Cramped | Cramped | Yes | Yes | Yes | Yes | Yes |
| Compilable on this machine | Yes | Yes | Yes | GTK 3 only | Yes: `wayland-client` or `xcb`, cairo, Pango | Yes | Depends on the toolkit |
| Effort | Small | Small | Medium | Large | Large | Largest | Medium |

Accessibility and effort entries are judgments from the sources above, not measurements.

## Recommendation

1. **Settle the protocol and the render-only rule first.** Both hold for every option and neither depends on a toolkit.
2. **If a browser-rendered interface is acceptable, choose B, without JavaScript, as a separate binary with no `cc_deps`.** It is the only graphical option that Rattle can write today with no new axiom. It keeps the proved-build option open and gets fonts and accessibility from the browser. Its cost is the loopback HTTP surface, which needs the listed defences and tests of its own.
3. **If "native" means a toolkit window with real widgets, Rattle can't provide it within the current rules. Prefer E over C.** C1 is Rattle in name: an unproved binary resting on hundreds of contracts that nothing checks. C2 rebuilds a toolkit without accessibility. C3 is a C program. E places the same trust in a toolkit, uses that toolkit's own language and accessibility, and the protocol keeps it away from the proof boundary.
4. **Don't pursue D.** It is blocked today, and unblocked it is the most work for the least accessible result.
5. **Keep A1 as the interface that always works,** including over SSH and without a display.

## Decision needed

Before any GUI code is written, the owner decides:

1. Does "native graphical interface" admit a browser-rendered interface served locally (B)? Does it admit a terminal interface (A)?
2. For B: do HTML and CSS written by Rattle code count as a new language in the repository? Is JavaScript excluded?
3. For B: is a loopback TCP listener guarded by a URL secret acceptable under the single-user model, given that the `control` socket is `0600`?
4. If a toolkit window is required: a non-Rattle client in a separate repository (E), or an unproved Rattle binary over a C binding (C1)? Which toolkit and language? Either needs a change to `AGENTS.md`.
5. Must the interface binary carry a verdict, or is `proved = False` acceptable for a process that is only a protocol client?
6. Which new axioms are allowed, in which binary, and who audits them: the termios pair (A2), a descriptor-passing shim (D), a canvas shim (C2)?
7. Which changes to ask of Rattle: `TCSETS`, control data on `sendmsg`/`recvmsg`, starting a process. The last two would also shrink the mount shim.
8. How the client protocol keeps a busy client from stalling the mount (bounded requests on `control`, or a separate reader), and confirmation that clients receive computed diffs, merges and plans instead of computing them.
