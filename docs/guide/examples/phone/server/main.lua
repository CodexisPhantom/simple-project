local sent = tonumber(GetResourceKvp("sent")) or 0
local isDirty = false

local function deliver(from: string, to: PlayerId?, text: string)
    TriggerClientEvent("phone:receive", to, { from = from, text = text })
    sent += 1
    isDirty = true
end

RegisterNetEvent("phone:send")

AddEventHandler("phone:send", function(message: Event_send, player: PlayerId)
    deliver(GetPlayerName(player), message.to, message.text)
    Player(player).state.lastMessage = { value = GetGameTimer(), replicated = true }
end)

RegisterCommand("broadcast", function(_, args: Command_broadcast)
    for _ = 1, args.repeats do
        deliver("server", nil, args.text)
        Wait(Config.pause * 1000)
    end
end)

-- Stored now and then: a script may write only so often.
CreateThread(function()
    while true do
        Wait(1000)
        if isDirty then
            isDirty = false
            SetResourceKvp("sent", tostring(sent))
        end
    end
end)

exports("sent", function(): number
    return sent
end)
