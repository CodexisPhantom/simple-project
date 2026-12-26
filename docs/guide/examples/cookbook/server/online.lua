-- `online` lists who is on the server.
RegisterCommand("online", function()
    local players = GetPlayers()
    print(`{#players} online`)
    for _, player in players do
        print(`{player}: {GetPlayerName(player)}, {GetPlayerPing(player)} ms`)
    end
end)
