#!/usr/bin/env bash
set -euo pipefail

dir=${1:?usage: sudo server.sh <folder for the client key> [--with-sudo]}
port=22922
address=${BURROW_TEST_ADDRESS:-127.0.0.1}
home=/etc/burrow-test
password=burrow-test-password
secret=JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP
program=/usr/sbin/burrow-test-sshd

mkdir -p "$home" "$dir" /run/sshd
for user in burrow-key burrow-password burrow-code burrow-deploy; do
  id "$user" >/dev/null 2>&1 || useradd -m -s /bin/bash "$user"
  echo "$user:$password" | chpasswd
done
shells=burrow-sh
id burrow-sh >/dev/null 2>&1 || useradd -m -s /bin/sh burrow-sh
for shell in zsh fish; do
  if command -v "$shell" >/dev/null; then
    id "burrow-$shell" >/dev/null 2>&1 || useradd -m -s "$(command -v "$shell")" "burrow-$shell"
    shells="$shells burrow-$shell"
  fi
done
if [ -d /home/burrow-zsh ]; then
  install -m 644 -o burrow-zsh -g burrow-zsh /dev/null /home/burrow-zsh/.zshrc
  printf 'skip_global_compinit=1\n' > /home/burrow-zsh/.zshenv
  chown burrow-zsh:burrow-zsh /home/burrow-zsh/.zshenv
fi

rm -f "$home"/host "$home"/host.pub "$dir"/id "$dir"/id.pub
ssh-keygen -q -t ed25519 -N "" -f "$home/host"
ssh-keygen -q -t ed25519 -N "" -C burrow-test -f "$dir/id"
for user in burrow-key burrow-deploy $shells; do
  install -d -m 700 -o "$user" -g "$user" "/home/$user/.ssh"
  install -m 600 -o "$user" -g "$user" "$dir/id.pub" "/home/$user/.ssh/authorized_keys"
done
rm -f "$home"/ca "$home"/ca.pub "$dir"/cert "$dir"/cert.pub "$dir"/cert-cert.pub
ssh-keygen -q -t ed25519 -N "" -f "$home/ca"
ssh-keygen -q -t ed25519 -N "" -C certified -f "$dir/cert"
ssh-keygen -q -s "$home/ca" -I burrow-test -n burrow-deploy -V -5m:+1d "$dir/cert.pub"
chmod 644 "$dir/id" "$dir/cert"

if [ "${2:-}" = --with-sudo ]; then
  printf 'burrow-password ALL=(ALL) ALL\nburrow-code ALL=(ALL) NOPASSWD: ALL\n' > /etc/sudoers.d/burrow-test
  chmod 440 /etc/sudoers.d/burrow-test
  visudo -c -f /etc/sudoers.d/burrow-test >/dev/null
fi

printf '%s\n" TOTP_AUTH\n' "$secret" > "$home/burrow-code"
chmod 400 "$home/burrow-code"

cat > /etc/pam.d/burrow-test-sshd <<PAM
auth required pam_unix.so
auth required pam_google_authenticator.so secret=$home/\${USER} user=root nullok
account required pam_unix.so
session required pam_unix.so
PAM

cat > "$home/sshd_config" <<CONF
Port $port
ListenAddress $address
HostKey $home/host
PidFile $home/pid
TrustedUserCAKeys $home/ca.pub
UsePAM yes
PasswordAuthentication no
KbdInteractiveAuthentication no
AllowUsers burrow-key burrow-password burrow-code burrow-deploy $shells
MaxStartups 100
Subsystem sftp internal-sftp
Match User burrow-password
  PasswordAuthentication yes
Match User burrow-code
  PubkeyAuthentication no
  KbdInteractiveAuthentication yes
CONF

if [ -f "$home/pid" ]; then
  kill "$(cat "$home/pid")" 2>/dev/null || true
  sleep 1
fi
cp -f --remove-destination /usr/sbin/sshd "$program"
"$program" -f "$home/sshd_config" -E "$home/log" || { cat "$home/log" >&2; exit 1; }
ssh-keygen -lf "$home/host.pub" | cut -d' ' -f2 > "$dir/fingerprint"
echo "$port" > "$dir/port"
echo "$address" > "$dir/address"
echo "$shells" > "$dir/shells"
echo "$password" > "$dir/password"
echo "$secret" > "$dir/totp"
echo "SSH test server is ready on $address:$port"
