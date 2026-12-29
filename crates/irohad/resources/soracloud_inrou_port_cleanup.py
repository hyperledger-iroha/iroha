import os
import signal
import sys
import time
port = int(sys.argv[1])
def listener_inodes():
    found = set()
    for table in ('/proc/net/tcp', '/proc/net/tcp6'):
        try:
            lines = open(table, encoding='ascii').read().splitlines()[1:]
        except OSError:
            continue
        for line in lines:
            cols = line.split()
            if len(cols) < 10 or cols[3] != '0A':
                continue
            try:
                local_port = int(cols[1].rsplit(':', 1)[1], 16)
            except ValueError:
                continue
            if local_port == port:
                found.add(cols[9])
    return found
def pids_for(inodes):
    pids = set()
    for pid in os.listdir('/proc'):
        if not pid.isdigit():
            continue
        fd_dir = f'/proc/{pid}/fd'
        try:
            fds = os.listdir(fd_dir)
        except OSError:
            continue
        for fd in fds:
            try:
                target = os.readlink(f'{fd_dir}/{fd}')
            except OSError:
                continue
            if target.startswith('socket:[') and target[8:-1] in inodes:
                pids.add(int(pid))
                break
    return pids
for sig in (signal.SIGTERM, signal.SIGKILL):
    victims = pids_for(listener_inodes())
    if not victims:
        break
    for pid in victims:
        if pid == 1:
            continue
        try:
            comm = open(f'/proc/{pid}/comm', encoding='utf-8').read().strip()
        except OSError:
            comm = 'unknown'
        print(f'Inrou prepare: terminating {comm} pid {pid} on port {port}', flush=True)
        try:
            os.kill(pid, sig)
        except ProcessLookupError:
            pass
    time.sleep(0.5)
