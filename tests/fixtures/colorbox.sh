#!/bin/sh
# bold green OK at top-left, then a status line
printf '\033[1;32mOK\033[0m normal text\n'
printf 'status: ready\n'
