//! What a script of the real server keeps is there after a restart, for it alone.

mod common;

use common::{Server, write};

fn manifest(command: &str, capabilities: &str) -> String {
    format!(
        "capabilities = [{capabilities}]\n[[commands]]\nname = \"{command}\"\n\
         args = {{ owner = \"string:0..32\" }}\n"
    )
}

#[test]
fn a_value_outlives_its_resource() {
    let mut server = Server::with("kvp", |folder| {
        let script = "RegisterCommand('bank', function(_, args)
            print('was ' .. tostring(GetResourceKvp('owner')))
            SetResourceKvp('owner', args.owner)
        end)";
        let manifest_of_bank = manifest("bank", r#""kvp.read", "kvp.write""#);
        write(folder, "bank", &manifest_of_bank, script);
        let script = "RegisterCommand('thief', function(_, args)
            print('sees ' .. tostring(GetResourceKvp('owner')))
            print(pcall(SetResourceKvp, 'owner', args.owner))
        end)";
        write(folder, "thief", &manifest("thief", r#""kvp.read""#), script);
        let lines = "[resources]\nstart = [\"bank\", \"thief\"]\n";
        std::fs::write(folder.join(common::CONFIG), lines).expect("a file");
    });
    server.logs("thief 1.0.0 started");
    server.type_line("bank ann");
    server.logs("was nil");
    server.answers("restart bank", "bank 1.0.0 started");
    server.type_line("bank bob");
    server.logs("was ann");
    server.type_line("thief eve");
    let log = server.logs("kvp.write");
    assert!(log.contains("sees nil"), "{log}");
    server.type_line("bank eve");
    server.logs("was bob");
    assert!(server.folder.join("kvp").join("bank").is_dir());
}
