# Signing the builds

What each signature is for, what already works, and what only the owner of the project can set up.
Looked up in December 2026; check the linked pages before you decide.

| Signature | Tells people | State |
|---|---|---|
| GitHub attestation | the file was built by this repository's workflow, from this commit | works in `release.yml`, no setup |
| `SHA256SUMS` | the download is complete | works, no setup |
| GPG on the packages and on `SHA256SUMS` | the file is from the holder of the project's key; `dnf` and `zypper` can check it | ready, starts when the key is added |
| Windows code signing | who published the program; Windows shows a name instead of "Unknown publisher" | ready for SignPath, starts when the account is added |

None of these is faked when it is not set up: the step is skipped, and the release says nothing about it.

## 1. A place for the secrets

On GitHub: **Settings → Environments → New environment**, called `release`. Add yourself under *Required reviewers*, and
under *Deployment branches and tags* allow only tags `v*`. Nothing can then use the keys below without your click.

## 2. The Linux packages (free, about ten minutes)

Make a key that is used for nothing else, on your own computer. Choose the name and address you want people to see:

```sh
gpg --quick-generate-key "Carryall releases <ADDRESS>" rsa4096 sign 3y
gpg --armor --export-secret-keys "Carryall releases"     # the secret GPG_PRIVATE_KEY
gpg --armor --export "Carryall releases"                 # the public key
```

Put the first one and its passphrase into the environment as the secrets `GPG_PRIVATE_KEY` and `GPG_PASSPHRASE`. Keep an
offline copy of the key and of the revocation file GPG made. The release then holds signed `.rpm` files, a `.sig` next to
the `.deb`, the Arch package and the Flatpak, `SHA256SUMS.asc`, and the public key as `carryall-signing-key.asc`. Publish the key's
fingerprint in the README too: a key that is only next to the files it signs proves nothing by itself.

People check it with:

```sh
gpg --import carryall-signing-key.asc && gpg --verify SHA256SUMS.asc SHA256SUMS && sha256sum -c --ignore-missing SHA256SUMS
sudo rpm --import carryall-signing-key.asc     # then dnf and zypper check the package themselves
```

## 3. The Windows program

| Way | Cost | Who can | Publisher shown |
|---|---|---|---|
| [SignPath Foundation](https://signpath.org/terms) | free for open source | projects that meet its conditions and have some reputation; not every project is accepted | SignPath Foundation |
| [Azure Artifact Signing](https://learn.microsoft.com/en-us/azure/artifact-signing/quickstart) | monthly fee | organisations in a list of countries; **individuals only in the United States and Canada** | you |
| A certificate from a certificate authority | yearly fee | a person or company that passes the identity check | you |
| [Microsoft Store](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/smartscreen-reputation) | see there | needs a Store package, which Carryall does not have yet | signed by Microsoft |

**Signing does not make the SmartScreen warning vanish at once.** Microsoft says a new file can still be warned about until
it has a good reputation, and that the expensive EV certificates no longer skip this. What signing changes is that the
reputation can carry over from one version to the next.

The workflow is prepared for SignPath, as it is free and fits this project (GPL licence, public source, built by GitHub):

1. Publish a release first: SignPath asks for a project that is already released. Turn on two-factor sign-in on GitHub.
2. Apply at [signpath.org](https://signpath.org/). You accept their terms yourself.
3. In SignPath, link the GitHub repository as a trusted build system, and make an artifact configuration for a zip with
   one `.exe` that requires the product name `Carryall` (the build sets it).
4. On GitHub, in the `release` environment, add the secret `SIGNPATH_API_TOKEN`. Under **Settings → Secrets and variables →
   Actions → Variables**, for the repository, add `SIGNPATH_ORGANIZATION_ID`, `SIGNPATH_PROJECT` and `SIGNPATH_POLICY`.
5. Add the section their terms ask for to the README, called **Code signing policy**: the sentence "Free code signing
   provided by SignPath.io, certificate by SignPath Foundation", who may change the code and who approves a release, and
   "This program will not transfer any information to other networked systems unless specifically requested by the user
   or the person installing or operating it". Not before you are accepted: until then it would not be true.

From then on each release waits up to three hours for your approval at SignPath. If the file that comes back has no valid
signature, there is no release.

## What has been run

The GPG step was run in an Ubuntu 24.04 container with a throwaway key: right passphrase, wrong passphrase, and no key.
The workflow itself, and everything at SignPath, has not been run.
