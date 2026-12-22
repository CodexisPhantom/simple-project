-- A thread runs until it waits, and goes on when the time is over.
CreateThread(function()
    while true do
        print(`{#GetPlayers()} players`)
        Wait(60_000)
    end
end)
