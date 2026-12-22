RegisterNetEvent("$NAME:closed")

AddEventHandler("$NAME:closed", function(closed: Event_closed, player: PlayerId)
    print(`{GetPlayerName(player)} closed the panel after {closed.presses} clicks`)
end)
