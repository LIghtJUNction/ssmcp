#!/usr/bin/env bash
set -u

run_directory=$1
# Konsole expands environment variables in PTY arguments. Decode the exact
# settings here so quoting and expansion happen only in the configured Bash command.
printf -v directory '%b' "${2//%/\\x}"
printf -v command_line '%b' "${3//%/\\x}"

case "$directory" in
  \~) directory=$HOME ;;
  \~/*) directory=$HOME/${directory:2} ;;
  /*) ;;
  *) exit 64 ;;
esac
cd -- "$directory" || exit 64
entry='export SSMCP_SESSION_ACTIVITY_PID=$$; exec -- '"$command_line"
bash -n -c "$entry" || exit 66

# The first CLI on the shell's PATH may predate the widget and its config.
# Prefer the dedicated installation, then the first compatible PATH entry.
compatible_ssmcp_dir() {
  local candidate version
  while IFS= read -r candidate; do
    [[ -f $candidate && -x $candidate ]] || continue
    version=$("$candidate" --version 2>/dev/null) || continue
    if [[ $version =~ ^ssmcp\ (0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]] &&
      (( BASH_REMATCH[1] > 0 || BASH_REMATCH[2] > 10 ||
        (BASH_REMATCH[2] == 10 && BASH_REMATCH[3] >= 61) )); then
      dirname -- "$candidate"
      return
    fi
  done
  return 1
}

dedicated_bin=${XDG_DATA_HOME:-$HOME/.local/share}/ssmcp-omarchy/bin
if bin=$(compatible_ssmcp_dir < <(printf '%s\n' "$dedicated_bin/ssmcp"; type -aP ssmcp)); then
  export PATH="$bin:$PATH"
elif [[ $command_line == ssmcp || $command_line == ssmcp[[:space:]]* ]]; then
  printf 'SSMCP for Omarchy requires ssmcp 0.10.61 or newer. Install it in %s or on the Omarchy Shell PATH.\n' "$dedicated_bin" >&2
  exit 69
fi

umask 077
mkdir -m 700 -- "$run_directory" || exit 67
trap 'rm -f -- "$run_directory/calls.json" "$run_directory/calls.tmp"; rmdir -- "$run_directory"' EXIT
export SSMCP_SESSION_ACTIVITY_PATH="$run_directory/calls.json"

# Preserve PTY input for the child while the supervisor waits for either exit
# or the widget's stop signal. The CLI handles graceful session shutdown.
bash -c "$entry" <&0 &
client_pid=$!

trap 'kill -TERM "$client_pid" 2>/dev/null; wait "$client_pid" 2>/dev/null; exit 0' HUP INT TERM
wait "$client_pid"
