#!/usr/bin/env bash
# TEMPORARY diagnostic: repeat test:web, and on a hang capture the stuck processes.
set -u
export NODE_OPTIONS="--report-on-signal --report-signal=SIGUSR2 --report-directory=/tmp/reports"
mkdir -p /tmp/reports
for i in $(seq 1 "$1"); do
  start=$(date +%s)
  npm run test:web > /tmp/run.log 2>&1 &
  runner=$!
  while kill -0 "$runner" 2>/dev/null; do
    sleep 5
    if (( $(date +%s) - start > 330 )); then
      echo "::error::run $i hung"
      echo "--- last test output"; tail -5 /tmp/run.log
      echo "--- processes"; ps -eo pid,ppid,stat,wchan:32,pcpu,time,nlwp,args --forest | grep -Ev '\]$'
      for pid in $(pgrep -f 'node.*test'); do
        echo "=================== pid $pid: $(tr '\0' ' ' < /proc/$pid/cmdline)"
        echo "--- threads"; ps -L -o tid,stat,wchan:32,pcpu,time,comm -p "$pid"
        echo "--- fds"; ls -l /proc/$pid/fd
      done
      sudo apt-get install -y gdb >/dev/null 2>&1 || true
      for pid in $(pgrep -f 'node.*test'); do
        echo "=================== gdb $pid"
        sudo gdb -batch -p "$pid" -ex 'set pagination off' -ex 'thread apply all bt' 2>&1 | grep -v '^\[New LWP'
      done
      for pid in $(pgrep -f 'node.*test'); do kill -USR2 "$pid"; done
      sleep 10
      for f in /tmp/reports/*.json; do
        [ -e "$f" ] || { echo "no diagnostic report written"; break; }
        echo "=================== report $f"
        node -e 'const r=require(process.argv[1]);console.log(JSON.stringify({cmd:r.header.commandLine,js:r.javascriptStack,native:r.nativeStack.slice(0,30),libuv:r.libuv.filter(h=>h.is_active)},null,1))' "$f"
      done
      exit 1
    fi
  done
  wait "$runner"; rc=$?
  echo "run $i rc=$rc $(( $(date +%s) - start ))s"
  if (( rc != 0 )); then tail -60 /tmp/run.log; exit 1; fi
done
