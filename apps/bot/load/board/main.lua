CreateThread(function()
    local turns = 0
    while true do
        Wait(500)
        turns = turns + 1
        GlobalState["score" .. turns % 8] = { value = turns, replicated = true }
    end
end)
