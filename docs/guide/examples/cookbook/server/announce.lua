-- Tells everybody something again and again.
local seconds = 45

CreateThread(function()
    while true do
        Wait(seconds * 1000)
        TriggerClientEvent("cookbook:notice", nil, { text = "Read the rules: example.net/rules" })
    end
end)
