CreateThread(function()
    while true do
        Wait(1000)
        local pings, named = 0, 0
        for _, player in ipairs(GetPlayers()) do
            if GetPlayerName(player) then named = named + 1 end
            pings = pings + (GetPlayerPing(player) or 0)
            -- A full server is not gone through in one tick.
            if named % 64 == 0 then Wait(0) end
        end
        GlobalState.players = { value = named, replicated = true }
        GlobalState.ping = { value = named > 0 and pings // named or 0, replicated = true }
    end
end)
