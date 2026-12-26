-- `boot <player> <reason>` removes a player. Who may type it is for the server owner to say.
RegisterCommand("boot", function(_, args: Command_boot)
    local name = GetPlayerName(args.who)
    KickPlayer(args.who, args.reason)
    print(`removed {name}: {args.reason}`)
end)
