-- Tells everybody something every few minutes. The server owner sets the number in server.cfg:
-- `set cookbook_minutes 10`.
local minutes = GetConvarInt("cookbook_minutes", 5)

CreateThread(function()
    while true do
        Wait(minutes * 60 * 1000)
        TriggerClientEvent("cookbook:notice", nil, { text = "Read the rules: example.net/rules" })
    end
end)
