# Package descriptions

Files that let package managers install the released Burrow. They only point to the files on GitHub Releases.

After a release, change the version and the checksums in all of them:

```
bash packaging/update.sh 1.2.3
```

## winget

Check the files, then send them to [winget-pkgs](https://github.com/microsoft/winget-pkgs) as `manifests/p/PanPeryskop/Burrow/<version>/`.

```
winget validate --manifest packaging/winget
```

## Scoop

Works straight from this repository:

```
scoop install https://raw.githubusercontent.com/PanPeryskop/Burrow/main/packaging/scoop/burrow.json
```

## Homebrew

Needs a repository named `homebrew-burrow` with the file in `Casks/burrow.rb`. Then:

```
brew install --cask panperyskop/burrow/burrow
```

Burrow is not signed by Apple, so macOS stops the first start. Allow it once in System Settings > Privacy & Security.

## AUR

Needs an AUR account. Put `PKGBUILD` in the `burrow-bin` repository and run `makepkg --printsrcinfo > .SRCINFO` before pushing.
