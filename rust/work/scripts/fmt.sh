#!/bin/bash
# fmt.sh DIR: cargo fmt of a worktree, on rustgate
E="ssh -F $HOME/fundb-pg-ops/ssh_config"; rsync -a --delete --exclude target -e "$E" $1/rust/ rustgate:/root/w/quick/ && $E rustgate '. /root/env.sh; cd /root/w/quick && cargo fmt --all' && rsync -a --exclude target -e "$E" rustgate:/root/w/quick/crates/ $1/rust/crates/
