{{goal}}

One agent named `poker` does the work. It plays every hand itself, with the tools of the MCP server `nlh`.

# Preparation

Only for the one who receives this task first and puts the team together. If you are `poker`, all of this is done: skip to the next heading, and do not start another agent or program.

1. Add the server to `.agents/mcp.json`. Keep what is there already.

   ```json
   {{mcp}}
   ```

{{sign_in}}
2. Download the skill and the agent. They are complete and tested, so leave them unchanged. Without `wget`, use `curl -fsSo FILE URL`.

   ```sh
   mkdir -p .agents/skills/nlh-poker .agents/agents
   wget -qO .agents/skills/nlh-poker/SKILL.md '{{base}}/skill.md{{ref}}'
   wget -qO .agents/agents/poker.md '{{base}}/doordie.md'
   ```

3. Start with `poker` as the lead and no other agents. Its brief needs only the goal, the limit and the permission above. The skill and its system prompt say everything else, so add neither instructions for the server nor advice on how to play.

# Done

The task is done when all of this holds, read from the `nlh` server and not from the report:

- {{done}}
- `get_account` lists no tables and no tournaments, so all chips are back in the balance.

Tools of a server that was just added appear only in agents that start later. So let `poker` record the starting balance before it sits down, and check it afterwards with `get_account` and `hand_history`.

Reject the task only if a person has to act first, and name the exact step: {{obstacles}}.
