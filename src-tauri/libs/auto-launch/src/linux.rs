use crate::AutoLaunch;
use crate::Result;
use std::fs;
use std::io::Write;
use std::path::PathBuf;

/// Linux implement
impl AutoLaunch {
    /// Create a new AutoLaunch instance
    /// - `app_name`: application name
    /// - `app_path`: application path
    /// - `args`: startup args passed to the binary
    ///
    /// ## Notes
    ///
    /// The parameters of `AutoLaunch::new` are different on each platform.
    pub fn new(app_name: &str, app_path: &str, args: &[impl AsRef<str>]) -> AutoLaunch {
        AutoLaunch {
            app_name: app_name.into(),
            app_path: app_path.into(),
            args: args.iter().map(|s| s.as_ref().to_string()).collect(),
        }
    }

    /// Enable the AutoLaunch setting
    ///
    /// ## Errors
    ///
    /// - failed to create dir `~/.config/autostart`
    /// - failed to create file `~/.config/autostart/{app_name}.desktop`
    /// - failed to write bytes to the file
    pub fn enable(&self) -> Result<()> {
        let data = format!(
            "[Desktop Entry]\n\
            Type=Application\n\
            Version=1.0\n\
            Name={}\n\
            Comment={} startup script\n\
            Exec={}\n\
            StartupNotify=false\n\
            Terminal=false",
            self.app_name,
            self.app_name,
            exec_line(&self.app_path, &self.args)
        );

        let dir = get_dir();
        if !dir.exists() {
            // A new user has no `~/.config` yet
            fs::create_dir_all(&dir)?;
        }
        fs::File::create(self.get_file())?.write_all(data.as_bytes())?;
        Ok(())
    }

    /// Disable the AutoLaunch setting
    ///
    /// ## Errors
    ///
    /// - failed to remove file `~/.config/autostart/{app_name}.desktop`
    pub fn disable(&self) -> Result<()> {
        let file = self.get_file();
        if file.exists() {
            fs::remove_file(file)?;
        }
        Ok(())
    }

    /// Check whether the AutoLaunch setting is enabled
    pub fn is_enabled(&self) -> Result<bool> {
        Ok(self.get_file().exists())
    }

    /// Get the desktop entry file path
    fn get_file(&self) -> PathBuf {
        get_dir().join(format!("{}.desktop", self.app_name))
    }
}

/// The `Exec` of a desktop entry. The path is quoted, because a folder can have a space in its name.
pub fn exec_line(app_path: &str, args: &[String]) -> String {
    let mut path = String::new();
    for c in app_path.chars() {
        match c {
            '"' | '`' | '$' => path.extend(['\\', '\\', c]),
            '\\' => path.push_str(r"\\\\"),
            '%' => path.push_str("%%"),
            _ => path.push(c),
        }
    }
    let mut line = format!("\"{path}\"");
    for arg in args {
        line.push(' ');
        line.push_str(arg);
    }
    line
}

/// Get the autostart dir
fn get_dir() -> PathBuf {
    dirs::home_dir().unwrap().join(".config").join("autostart")
}

#[cfg(test)]
mod tests {
    use super::exec_line;

    #[test]
    fn the_path_can_have_spaces_and_special_characters() {
        assert_eq!(exec_line("/usr/bin/pastebar", &[]), r#""/usr/bin/pastebar""#);
        assert_eq!(
            exec_line("/home/a b/100%.AppImage", &["--hidden".into()]),
            r#""/home/a b/100%%.AppImage" --hidden"#
        );
        assert_eq!(exec_line("/a$b", &[]), r#""/a\\$b""#);
    }
}
