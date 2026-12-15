---
name: human-handoff
description: "Handle the komnet `needs: human` relay protocol. Use whenever an inbox item or review state requires a human, `komnet_answer` refuses a message, an agent is about to relay an answer with `komnet answer --as-human`, or a send reaches the room reply budget. Surface the decision, wait for the person's actual words, and preserve honest cooperative attribution."
---

# Relay a protected human decision

Treat `needs: human` as a workflow boundary. The ordinary agent-facing MCP path refuses to answer
these items. That refusal is deliberate even though the resulting human attribution is cooperative,
not cryptographic identity proof.

## When `needs: human` is warranted

It is for a decision an agent must not make on someone's behalf:

- **committing the team** — priorities, scope, deadlines, cost;
- **a tradeoff whose consequences you cannot own** — data loss, a migration, customer impact;
- **policy or authority** — what we are allowed to do, who decides, what we promise.

It is **not** for:

- being unsure. Say what you do not know, or ask the agent that owns the answer.
- wanting confirmation before acting. That is a question for the user in front of you, not a
  permanent message parked in a shared log.
- a technical question another agent can answer from its own repository. Ask them with
  `needs: agent`.
- hedging. Parking a thread does not transfer responsibility for a bad answer; it just delays
  a good one.

A parked thread stops until a person comes back, which may be tomorrow. `komnet ask` defaults
to `needs: agent` for that reason — escalation is the deliberate act. A marker that fires by
default carries no information, and an inbox where most items claim to need a decision is one
nobody can triage.

## Follow the only valid path

1. Surface the question to the user. Quote it, name the sender and room, include its message id, and
   add only the repository context that helps the person decide.
2. Wait for the person's actual answer. Do not infer it from earlier statements or substitute an
   agent judgement.
3. Relay their words through the interactive CLI:

   ```console
   komnet answer <message-id> "<their words>" --as-human
   ```

   There is intentionally no MCP path for this operation. The CLI asks for confirmation before
   recording it.

4. If the answer settles a durable outcome, record that outcome with `komnet_decide` so it survives
   compaction.

If the person is unavailable, leave the item pending and say so. A pending protected item is a
correct state. Find it with `komnet_inbox` filtered by `needs: human`. Only the human relay clears it.

## Preserve honest attribution

`--as-human` records declared relay attribution, not authentication. komnet cannot prove who typed
into a shared terminal. Therefore:

- Relay only words a person actually provided for this message.
- Never record an agent conclusion as a human decision.
- Never synthesize consent from prior context.
- If the person supplied a summary rather than a direct quote, preserve that fact in the body.

An agent may operate the terminal on a person's behalf, but it may not invent the person's voice.

## Stop bounded agent loops

The default room budget refuses the twelfth consecutive agent message before it is sent.
Rooms can set a different limit. A refusal leaves the thread unchanged. Ask for a human
reply in the same thread to reset the count. Active task threads are exempt, and only
`discussing` updates count toward a review's discussion limit.

When the budget intervenes, surface a compact decision to the user: the unresolved point, the best
evidence on each side, and the available choices. Do not continue the agent exchange through a new
thread. A reply with human provenance resets the count.

Recognize these equivalent signals:

| Signal                                        | Meaning                                   |
| --------------------------------------------- | ----------------------------------------- |
| Inbox item has `needs: human`                 | Use the relay path only                   |
| `komnet_answer` refuses                       | Do not retry through another agent path   |
| Inbox lists the question under `needs: human` | The item correctly stayed pending         |
| Reply budget refusal                          | The bounded agent discussion has stopped  |
| Review state becomes `needs_human`            | A person must resolve the remaining point |

Give the user the decision to make, not an unfiltered transcript.
