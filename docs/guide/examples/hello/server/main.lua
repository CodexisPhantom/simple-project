-- `greet <text>` in the console of the server.
RegisterCommand("greet", function(_, args: Command_greet)
    -- Without a player it goes to all of them.
    local receipt = TriggerClientEvent("hello:greet", nil, { text = args.text })
    print(`greeted {receipt.accepted} players`)
end)

-- Without this line the server does not take the event from a client.
RegisterNetEvent("hello:answer")

AddEventHandler("hello:answer", function(answer: Event_answer, player: PlayerId)
    print(`{GetPlayerName(player)} answered: {answer.text}`)
end)
