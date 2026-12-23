CreateThread(function()
    local beats = 0
    while true do
        Wait(1000)
        beats = beats + 1
        TriggerClientEvent("clock:beat", nil, { beats = beats })
    end
end)
