# ADR 0028 — Preserve local work across subscription changes

## Context

The outbox publishes commits from subscribed room worktrees. Leaving a room
could hide an offline send from every subsequent sync. Leaving also cleared
the inbox rows used for [exact completion](0026-exact-inbox-completion-and-read-evidence.md).
After rejoining, a question that already had an answer could appear pending again.

## Decision

Under the network lock, compare the named room branch with its remote-tracking
ref. The branch retains queued commits even if its worktree has disappeared.
Sync recreates a removed worktree before checking for interrupted seals and
publishing queued messages. If Git still registers the missing directory,
sync reports the error and keeps the queued commits. Restore the directory
before retrying. Refuse to leave while commits remain unpublished
or the worktree is detached or on the wrong branch. A client that
opened the network before another client left must recheck the subscription
before recreating a missing worktree or replaying a room without a cursor.

On leave, keep each completed message ID and its completion time in one
room-specific entry in the existing schema 3 metadata. Remove the inbox rows
and cursor in the same transaction. The first successful sync after rejoining
consumes that entry and restores the original completion times for matching
live messages. Only pending items appear in delivery notifications.

## Alternatives rejected

Publishing during leave would require connectivity and could delay an ordinary
subscription change. Keeping old inbox rows would expose messages from rooms
the user left. A single watermark would also hide skipped messages.

## Consequences

An interrupted replay can retry with the same completion evidence. The first
successful replay discards entries for messages outside the live window.
Older clients can read the restored rows. Complete the rejoin and sync on the
new client before rolling back, since older clients ignore the saved metadata.
