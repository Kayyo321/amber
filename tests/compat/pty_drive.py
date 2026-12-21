"""Drive a terminal program through a pseudo-terminal, as a person at a keyboard would.

    python3 pty_drive.py STEPS -- COMMAND [ARGS...]

STEPS is a file of lines, run in order:
    sleep SECONDS
    send TEXT      TEXT with Python escapes: \\x1b is Escape, \\r is Enter, \\x0f is Ctrl+O
    wait_exit SECONDS
The program's screen output is drained and thrown away. Exit status: the program's.
"""
import os, pty, select, signal, struct, sys, time, fcntl, termios

def main():
    steps_file = sys.argv[1]
    command = sys.argv[sys.argv.index("--") + 1:]
    pid, fd = pty.fork()
    if pid == 0:
        os.environ["TERM"] = "xterm"
        os.execvp(command[0], command)
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 0, 0))

    def drain(seconds):
        end = time.time() + seconds
        while True:
            left = end - time.time()
            if left <= 0:
                return
            r, _, _ = select.select([fd], [], [], left)
            if r:
                try:
                    if not os.read(fd, 65536):
                        return
                except OSError:
                    return

    status = None
    for line in open(steps_file):
        line = line.rstrip("\n")
        if not line or line.startswith("#"):
            continue
        verb, _, arg = line.partition(" ")
        if verb == "sleep":
            drain(float(arg))
        elif verb == "send":
            os.write(fd, arg.encode().decode("unicode_escape").encode())
            drain(0.2)
        elif verb == "wait_exit":
            end = time.time() + float(arg)
            while time.time() < end:
                drain(0.2)
                done, st = os.waitpid(pid, os.WNOHANG)
                if done:
                    status = st
                    break
    if status is None:
        done, st = os.waitpid(pid, os.WNOHANG)
        if done:
            status = st
        else:
            os.kill(pid, signal.SIGKILL)
            _, status = os.waitpid(pid, 0)
            print("pty_drive: program did not exit; killed", file=sys.stderr)
            sys.exit(124)
    sys.exit(os.waitstatus_to_exitcode(status))

main()
