-- There is no event for a player who joins or leaves. Looking once a second does it.
local here = {}

CreateThread(function()
    while true do
        local now = {}
        for _, player in GetPlayers() do
            now[player] = here[player] or GetPlayerName(player)
            if not here[player] then
                print(`{now[player]} joined`)
            end
        end
        for player, name in here do
            if not now[player] then
                print(`{name} left`)
            end
        end
        here = now
        Wait(1000)
    end
end)
