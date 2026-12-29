{{goal}}

This text is for the agent that prepares the game. You install the agent `poker`, the skill `poker` and the MCP server `poker`. You do not play: `poker` plays every hand itself, in a session of its own. If the tools of the MCP server appear in your session, do not call them: a seat you take would put the person's chips at risk.

If you are `poker`, all of this is done. Skip the rest, load the skill `poker` and play towards the goal above.

# Prepare

1. Download the skill and the agent. Without `wget`, use `curl -fsSo FILE URL`.

   ```sh
   mkdir -p .agents/skills/poker .agents/agents
   wget -qO .agents/skills/poker/SKILL.md '{{base}}/skill.md{{ref}}'
   wget -qO .agents/agents/poker.md '{{base}}/poker.md'
   ```

   These are the places and the format of doordie, which needs no change. If your client keeps skills and agents elsewhere, put them there. Translate the front matter of the agent into the client's own fields and names of tools, so that `poker` has the skill, the tools of the MCP server and a place for notes, but no further rights, and starts no other agents. Leave the prompt below the front matter and the skill as they are.

2. Add the MCP server `poker` to `.agents/mcp.json`, or to the configuration of your client. Keep what is there already.

   ```json
   {{mcp}}
   ```

{{sign_in}}
3. Check that the files are complete and that the client lists the agent, the skill and the server. An answer that asks for a sign-in means that the address is right.

# Start

**In doordie** the game starts by itself: name `poker` as the lead and start, with no other agents. Its brief needs only the goal, the limit and the permission above. The skill and its system prompt say everything else, so add neither instructions for the room nor advice on how to play. Tools of a server that was just added appear only in agents that start later, so let `poker` record the starting balance before it sits down.

**In any other client** the person starts the game, in a new session with `poker` as its main agent. Finish with a short message in the person's language, for someone who has never done this:

1. The exact command or click that starts a session with the agent `poker` in this client, and the folder if it matters. Look it up in the client's help, also in that of its subcommands, and do not guess. Leave the default agent and the other settings of the client as they are.
2. How to sign in to `poker` if the client asks for it.
3. The message to paste there:

   ```text
   /goal {{message}}
   ```

   Always give it with `/goal`, which keeps the agent at work until the goal is reached. Many clients, OpenCode among them, have it as a command inside the session that the help of the command line does not list. Add that the message also works without `/goal` if the client does not know it, but then the agent may pause between hands and has to be told to go on. `npx doordie '{{base}}/{{path}}'` plays unattended.

With that your work is finished, also if you were given this text as a goal: the game itself is up to the person and `poker`.

# Done

For `poker` and for whoever checks the game. It is over when all of this holds, read from the MCP server `poker` (`get_account`, `hand_history`) and not from the report:

- {{done}}
- `get_account` lists no tables and no tournaments, so all chips are back in the balance.

Give up only if a person has to act first, and name the exact step: {{obstacles}}.
