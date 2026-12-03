use serde::Serialize;

/// A command spelling exposed by Sextant's compatibility layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct CommandSpec {
    pub name: &'static str,
    pub aliases: &'static [&'static str],
    pub usage: &'static str,
}

const COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        name: "goto",
        aliases: &["go"],
        usage: "goto <x> <y> <z>|<x> <z>|<y>|<waypoint>|<block>",
    },
    CommandSpec {
        name: "goal",
        aliases: &[],
        usage: "goal [x y z]|[x z]|[y]|clear|reset|get",
    },
    CommandSpec {
        name: "thisway",
        aliases: &["forward"],
        usage: "thisway <distance>",
    },
    CommandSpec {
        name: "come",
        aliases: &[],
        usage: "come",
    },
    CommandSpec {
        name: "look",
        aliases: &[],
        usage: "look <yaw> <pitch>",
    },
    CommandSpec {
        name: "stop",
        aliases: &["cancel", "c"],
        usage: "stop",
    },
    CommandSpec {
        name: "forcecancel",
        aliases: &["fc"],
        usage: "forcecancel",
    },
    CommandSpec {
        name: "pause",
        aliases: &["p", "paws"],
        usage: "pause",
    },
    CommandSpec {
        name: "resume",
        aliases: &["r", "unpause", "unpaws"],
        usage: "resume",
    },
    CommandSpec {
        name: "path",
        aliases: &[],
        usage: "path",
    },
    CommandSpec {
        name: "invert",
        aliases: &[],
        usage: "invert",
    },
    CommandSpec {
        name: "eta",
        aliases: &[],
        usage: "eta",
    },
    CommandSpec {
        name: "proc",
        aliases: &["process"],
        usage: "proc",
    },
    CommandSpec {
        name: "destroy",
        aliases: &[],
        usage: "destroy [count] <block>...|<block>... [count]",
    },
    CommandSpec {
        name: "mine",
        aliases: &[],
        usage: "mine [count] <block>...|<block>... [count]",
    },
    CommandSpec {
        name: "cleararea",
        aliases: &[],
        usage: "cleararea <radius>|selection",
    },
    CommandSpec {
        name: "build",
        aliases: &[],
        usage: "build <blueprint> [x y z]",
    },
    CommandSpec {
        name: "litematica",
        aliases: &["schematica"],
        usage: "litematica <blueprint>",
    },
    CommandSpec {
        name: "explore",
        aliases: &[],
        usage: "explore [x z]",
    },
    CommandSpec {
        name: "explorefilter",
        aliases: &[],
        usage: "explorefilter <path> [invert]",
    },
    CommandSpec {
        name: "follow",
        aliases: &[],
        usage: "follow <uuid>|player <name>|players|entities|entity <type>",
    },
    CommandSpec {
        name: "farm",
        aliases: &[],
        usage: "farm [radius [waypoint]]|<crop> [count]|range <radius> [crop]",
    },
    CommandSpec {
        name: "tunnel",
        aliases: &[],
        usage: "tunnel [height width length]",
    },
    CommandSpec {
        name: "surface",
        aliases: &["top"],
        usage: "surface",
    },
    CommandSpec {
        name: "axis",
        aliases: &["highway"],
        usage: "axis [direction]",
    },
    CommandSpec {
        name: "find",
        aliases: &[],
        usage: "find <block>... [page]",
    },
    CommandSpec {
        name: "blacklist",
        aliases: &[],
        usage: "blacklist [block]|add <block>|remove <block>|clear",
    },
    CommandSpec {
        name: "portal",
        aliases: &[],
        usage: "portal <x> <y> <z>",
    },
    CommandSpec {
        name: "mount",
        aliases: &[],
        usage: "mount [entity]",
    },
    CommandSpec {
        name: "elytra",
        aliases: &[],
        usage: "elytra [reset|supported|launch|boost]",
    },
    CommandSpec {
        name: "craft",
        aliases: &[],
        usage: "craft <item>",
    },
    CommandSpec {
        name: "click",
        aliases: &[],
        usage: "click [slot] [left|right|quick|swap|throw|clone]",
    },
    CommandSpec {
        name: "leftclick",
        aliases: &[],
        usage: "leftclick",
    },
    CommandSpec {
        name: "rightclick",
        aliases: &[],
        usage: "rightclick",
    },
    CommandSpec {
        name: "item",
        aliases: &[],
        usage: "item <item>",
    },
    CommandSpec {
        name: "inventory",
        aliases: &[],
        usage: "inventory",
    },
    CommandSpec {
        name: "sel",
        aliases: &["selection", "s"],
        usage: "sel <pos1|pos2|clear|reset|undo|get|copy|paste|cleararea|replace|set|walls|shell|sphere|hsphere|cylinder|hcylinder|expand|contract|shift> ...",
    },
    CommandSpec {
        name: "waypoint",
        aliases: &["waypoints", "wp"],
        usage: "waypoint <save|go|goal|delete|info|clear> [tag] <name>|list [tag]",
    },
    CommandSpec {
        name: "sethome",
        aliases: &[],
        usage: "sethome [name]",
    },
    CommandSpec {
        name: "home",
        aliases: &[],
        usage: "home [name]",
    },
    CommandSpec {
        name: "set",
        aliases: &["setting", "settings"],
        usage: "set <setting> <value>|toggle <setting>|list|modified|save|reset|reset <name>",
    },
    CommandSpec {
        name: "reset",
        aliases: &["default"],
        usage: "reset",
    },
    CommandSpec {
        name: "get",
        aliases: &[],
        usage: "get <setting>",
    },
    CommandSpec {
        name: "modified",
        aliases: &["mod", "baritone", "modifiedsettings"],
        usage: "modified",
    },
    CommandSpec {
        name: "reload",
        aliases: &[],
        usage: "reload",
    },
    CommandSpec {
        name: "repack",
        aliases: &[],
        usage: "repack",
    },
    CommandSpec {
        name: "gc",
        aliases: &[],
        usage: "gc",
    },
    CommandSpec {
        name: "reloadall",
        aliases: &[],
        usage: "reloadall",
    },
    CommandSpec {
        name: "saveall",
        aliases: &[],
        usage: "saveall",
    },
    CommandSpec {
        name: "render",
        aliases: &[],
        usage: "render",
    },
    CommandSpec {
        name: "paused",
        aliases: &[],
        usage: "paused",
    },
    CommandSpec {
        name: "help",
        aliases: &["sextant"],
        usage: "help [command]",
    },
    CommandSpec {
        name: "version",
        aliases: &[],
        usage: "version",
    },
];

pub const CLIENT_USAGES: &[&str] = &[
    "sextant goto <x:number> <y:number> <z:number>",
    "sextant goto <x:number> <z:number>",
    "sextant goto <y:number>",
    "sextant go <x:number> <y:number> <z:number>",
    "sextant go <x:number> <z:number>",
    "sextant go <y:number>",
    "sextant goto <block:word>",
    "sextant goto <registry_name:id>",
    "sextant go <block:word>",
    "sextant goal <x:number> <y:number> <z:number>",
    "sextant goal <x:number> <z:number>",
    "sextant goal <y:number>",
    "sextant goal",
    "sextant goal clear",
    "sextant goal reset",
    "sextant goal get",
    "sextant thisway <distance:number>",
    "sextant come",
    "sextant look <yaw:number> <pitch:number>",
    "sextant stop",
    "sextant cancel",
    "sextant forcecancel",
    "sextant fc",
    "sextant pause",
    "sextant resume",
    "sextant path",
    "sextant invert",
    "sextant eta",
    "sextant proc",
    "sextant process",
    "sextant destroy <targets:text>",
    "sextant mine <targets:text>",
    "sextant cleararea <radius:integer>",
    "sextant cleararea selection",
    "sextant build <blueprint:text>",
    "sextant build <x:number> <y:number> <z:number> <blueprint:text>",
    "sextant litematica <blueprint:word>",
    "sextant schematica <blueprint:word>",
    "sextant explore",
    "sextant explore <x:number> <z:number>",
    "sextant explorefilter <filter:text>",
    "sextant follow <uuid:word>",
    "sextant follow player <name:word>",
    "sextant follow player <first:word> <second:word>",
    "sextant follow players",
    "sextant follow entities",
    "sextant follow entity <type:word>",
    "sextant follow entity <first:word> <second:word>",
    "sextant farm",
    "sextant farm <crop:word>",
    "sextant farm <crop:word> <count:integer>",
    "sextant farm <radius:integer>",
    "sextant farm <radius:integer> <waypoint:text>",
    "sextant farm range <range:integer>",
    "sextant farm range <range:integer> <crop:word>",
    "sextant tunnel",
    "sextant tunnel <height:integer> <width:integer> <length:integer>",
    "sextant surface",
    "sextant top",
    "sextant axis <direction:word>",
    "sextant axis",
    "sextant highway",
    "sextant highway <direction:word>",
    "sextant find",
    "sextant find <blocks:text>",
    "sextant blacklist <block:id>",
    "sextant blacklist",
    "sextant blacklist add <block:id>",
    "sextant blacklist remove <block:id>",
    "sextant blacklist clear",
    "sextant portal <x:number> <y:number> <z:number>",
    "sextant mount",
    "sextant mount <entity:word>",
    "sextant elytra",
    "sextant elytra <action:word>",
    "sextant craft <item:word> [all:word]",
    "sextant click <slot:integer> [mode:word]",
    "sextant click",
    "sextant leftclick",
    "sextant rightclick",
    "sextant item <item:word>",
    "sextant inventory",
    "sextant sel <action:word>",
    "sextant sel <action:word> <origin:vec3_uncentered>",
    "sextant sel replace <blocks:text>",
    "sextant sel r <blocks:text>",
    "sextant sel set <block:word>",
    "sextant sel s <block:word>",
    "sextant sel fill <block:word>",
    "sextant sel f <block:word>",
    "sextant sel w <block:word>",
    "sextant sel shl <block:word>",
    "sextant sel walls <block:word>",
    "sextant sel shell <block:word>",
    "sextant sel sphere <block:word>",
    "sextant sel hsphere <block:word>",
    "sextant sel cylinder <block:word> [axis:word]",
    "sextant sel hcylinder <block:word> [axis:word]",
    "sextant sel expand <direction:word> <blocks:integer>",
    "sextant sel expand <target:word> <direction:word> <blocks:integer>",
    "sextant sel contract <direction:word> <blocks:integer>",
    "sextant sel contract <target:word> <direction:word> <blocks:integer>",
    "sextant sel shift <direction:word> <blocks:integer>",
    "sextant sel shift <target:word> <direction:word> <blocks:integer>",
    "sextant waypoint <action:word> <name:word>",
    "sextant waypoint <action:word> <tag:word> <name:word>",
    "sextant waypoint list",
    "sextant waypoint list <tag:word>",
    "sextant waypoint save",
    "sextant waypoint save <name:word>",
    "sextant waypoint save <tag:word> <name:word>",
    "sextant waypoint info <name:word>",
    "sextant waypoint info <tag:word> <name:word>",
    "sextant waypoint clear <tag:word>",
    "sextant wp <action:word> <name:word>",
    "sextant wp <action:word> <tag:word> <name:word>",
    "sextant wp list",
    "sextant wp list <tag:word>",
    "sextant wp save",
    "sextant wp save <name:word>",
    "sextant wp save <tag:word> <name:word>",
    "sextant wp info <name:word>",
    "sextant wp info <tag:word> <name:word>",
    "sextant wp clear <tag:word>",
    "sextant sethome",
    "sextant sethome <name:word>",
    "sextant home",
    "sextant home <name:word>",
    "sextant set <setting:word>",
    "sextant set <setting:word> <value:text>",
    "sextant set toggle <setting:word>",
    "sextant set list",
    "sextant set modified",
    "sextant set save",
    "sextant set reset",
    "sextant set reset <setting:word>",
    "sextant setting",
    "sextant settings",
    "sextant reset",
    "sextant default",
    "sextant get <setting:word>",
    "sextant modified",
    "sextant reload",
    "sextant repack",
    "sextant gc",
    "sextant reloadall",
    "sextant saveall",
    "sextant render",
    "sextant paused",
    "sextant help",
    "sextant help <command:word>",
    "sextant version",
];

pub fn command_catalog() -> &'static [CommandSpec] {
    COMMANDS
}

pub fn find_command(name: &str) -> Option<&'static CommandSpec> {
    COMMANDS.iter().find(|command| {
        command.name.eq_ignore_ascii_case(name)
            || command
                .aliases
                .iter()
                .any(|alias| alias.eq_ignore_ascii_case(name))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_has_baritone_style_navigation_aliases() {
        assert_eq!(find_command("go").map(|command| command.name), Some("goto"));
        assert_eq!(
            find_command("goto").map(|command| command.usage),
            Some("goto <x> <y> <z>|<x> <z>|<y>|<waypoint>|<block>")
        );
        assert_eq!(
            find_command("goal").map(|command| command.usage),
            Some("goal [x y z]|[x z]|[y]|clear|reset|get")
        );
        assert!(find_command("thisway").is_some());
        assert_eq!(
            find_command("eta").map(|command| command.usage),
            Some("eta")
        );
        assert_eq!(
            find_command("process").map(|command| command.name),
            Some("proc")
        );
        assert_eq!(
            find_command("default").map(|command| command.name),
            Some("reset")
        );
        assert!(find_command("destroy").is_some());
        assert_eq!(
            find_command("invert").map(|command| command.usage),
            Some("invert")
        );
        assert_eq!(
            find_command("come").map(|command| command.usage),
            Some("come")
        );
        assert_eq!(
            find_command("look").map(|command| command.usage),
            Some("look <yaw> <pitch>")
        );
        assert_eq!(
            find_command("inventory").map(|command| command.usage),
            Some("inventory")
        );
        assert_eq!(
            find_command("click").map(|command| command.usage),
            Some("click [slot] [left|right|quick|swap|throw|clone]")
        );
        assert_eq!(
            find_command("leftclick").map(|command| command.usage),
            Some("leftclick")
        );
        assert_eq!(
            find_command("rightclick").map(|command| command.usage),
            Some("rightclick")
        );
        assert_eq!(
            find_command("blacklist").map(|command| command.usage),
            Some("blacklist [block]|add <block>|remove <block>|clear")
        );
        assert_eq!(find_command("gc").map(|command| command.usage), Some("gc"));
        assert_eq!(
            find_command("build").map(|command| command.usage),
            Some("build <blueprint> [x y z]")
        );
        assert_eq!(
            find_command("schematica").map(|command| command.name),
            Some("litematica")
        );
        assert_eq!(
            find_command("follow").map(|command| command.usage),
            Some("follow <uuid>|player <name>|players|entities|entity <type>")
        );
        assert_eq!(
            find_command("explore").map(|command| command.usage),
            Some("explore [x z]")
        );
        assert_eq!(
            find_command("tunnel").map(|command| command.usage),
            Some("tunnel [height width length]")
        );
        assert_eq!(
            find_command("reset").map(|command| command.usage),
            Some("reset")
        );
        assert_eq!(
            find_command("modified").map(|command| command.usage),
            Some("modified")
        );
        assert_eq!(
            find_command("set").map(|command| command.usage),
            Some("set <setting> <value>|toggle <setting>|list|modified|save|reset|reset <name>")
        );
        assert_eq!(
            find_command("settings").map(|command| command.name),
            Some("set")
        );
        assert_eq!(
            find_command("top").map(|command| command.name),
            Some("surface")
        );
        assert_eq!(
            find_command("wp").map(|command| command.name),
            Some("waypoint")
        );
        assert_eq!(
            find_command("render").map(|command| command.usage),
            Some("render")
        );
        assert_eq!(
            find_command("waypoint").map(|command| command.usage),
            Some("waypoint <save|go|goal|delete|info|clear> [tag] <name>|list [tag]")
        );
        assert_eq!(
            find_command("cancel").map(|command| command.name),
            Some("stop")
        );
    }

    #[test]
    fn unknown_commands_are_not_accidentally_accepted() {
        assert!(find_command("teleport_everywhere").is_none());
    }
}
