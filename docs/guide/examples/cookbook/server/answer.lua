-- `roll` answers whoever typed it: a player in their game, the console here.
RegisterCommand("roll", function(player: PlayerId?)
    local text = `you rolled {math.random(1, 6)}`
    if player then
        TriggerClientEvent("cookbook:notice", player, { text = text })
    else
        print(text)
    end
end)
