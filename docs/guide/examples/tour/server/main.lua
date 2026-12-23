local walked = tonumber(GetResourceKvp("walked")) or 0

local function keep(steps: number)
    walked = steps
    SetResourceKvp("walked", tostring(steps))
end

-- `tour <steps>` sends whoever types it, and from the console of the server everybody.
RegisterCommand("tour", function(player: PlayerId?, args: Command_tour)
    TriggerClientEvent("tour:start", player, { steps = args.steps })
end)

RegisterCommand("tour_reset", function()
    keep(0)
    print("nobody walked")
end)

RegisterNetEvent("tour:walked")

AddEventHandler("tour:walked", function(tour: Event_walked, player: PlayerId)
    keep(walked + tour.steps)
    -- A client can name any ped here, so nothing may depend on it but a number to look at.
    local state = Entity(tour.ped).state
    state.walked = { value = (state.walked or 0) + tour.steps, replicated = true }
    print(`{GetPlayerName(player)} walked {tour.steps} steps`)
end)

CreateThread(function()
    while true do
        Wait(10000)
        GlobalState.walked = { value = walked, replicated = true }
    end
end)

exports("walked", function(): number
    return walked
end)
