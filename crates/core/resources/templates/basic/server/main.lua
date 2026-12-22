-- `say <text>`, in the chat or in the console of the server.
RegisterCommand("say", function(player: PlayerId?, words: Command_say)
    -- The console is nobody.
    local name = if player then GetPlayerName(player) else "server"
    -- Without a player it goes to all of them.
    TriggerClientEvent("$NAME:said", nil, { name = name, text = words.text })
end)
