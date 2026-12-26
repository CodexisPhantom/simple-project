-- A value that every player's game can read at any time, also one who joins later.
RegisterCommand("motd", function(_, args: Command_motd)
    GlobalState.motd = { value = args.text, replicated = true }
end)
