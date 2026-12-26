-- What a file of `sixm test` can call besides the API of its side (docs/plan/scripting.md §7.7).
-- Written by hand: these functions are not part of the API, and no server and no player has them.

--- Adds a test. They run one after the other, each in a thread of its own, so a test may wait. The
--- time of a test is not real: Wait(60000) is over at once.
declare function Test(name: string, run: () -> ()): ()
--- Expect(value):toBe(expected) fails the test unless both are the same. Tables are the same when
--- everything in them is.
declare function Expect(value: any): { toBe: (self: any, expected: any) -> () }
--- Fails the test unless typeof(value) is this.
declare function ExpectType(value: any, expected: string): ()
--- Runs a function later. The test does not end before that.
declare function After(milliseconds: number, run: () -> ()): ()
--- Has the other side say something: a net event of the manifest, or a message of the page to its
--- script. Goes on once it was handled. An event returns true, and a page gets what the script
--- returned. When it was refused there are two values, nil and the reason. A page may also send a
--- text of its own instead of fields, which is how it is wrong.
declare function MockEvent(name: string, payload: ({ [string]: any } | string)?): (any, string?)
--- Gives a convar this value, as `set` and `setr` of server.cfg do: a server test sets what
--- GetConvar reads, and a client test what the server replicates to it.
declare function MockConvar(name: string, value: string): ()
