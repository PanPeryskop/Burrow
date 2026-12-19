#!/usr/bin/env bash
set -euo pipefail

dir=${1:?usage: sudo server.sh <folder for the client key>}
port=22922
home=/etc/burrow-test
password=burrow-test-password
secret=JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP
program=/usr/sbin/burrow-test-sshd

mkdir -p "$home" "$dir" /run/sshd
for user in burrow-key burrow-password burrow-code; do
  id "$user" >/dev/null 2>&1 || useradd -m -s /bin/bash "$user"
  echo "$user:$password" | chpasswd
done

rm -f "$home"/host "$home"/host.pub "$dir"/id "$dir"/id.pub
ssh-keygen -q -t ed25519 -N "" -f "$home/host"
ssh-keygen -q -t ed25519 -N "" -C burrow-test -f "$dir/id"
install -d -m 700 -o burrow-key -g burrow-key /home/burrow-key/.ssh
install -m 600 -o burrow-key -g burrow-key "$dir/id.pub" /home/burrow-key/.ssh/authorized_keys
chmod 644 "$dir/id"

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
ListenAddress 127.0.0.1
HostKey $home/host
PidFile $home/pid
UsePAM yes
PasswordAuthentication no
KbdInteractiveAuthentication no
AllowUsers burrow-key burrow-password burrow-code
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
cp /usr/sbin/sshd "$program"
"$program" -f "$home/sshd_config" -E "$home/log"
ssh-keygen -lf "$home/host.pub" | cut -d' ' -f2 > "$dir/fingerprint"
echo "$port" > "$dir/port"
echo "$password" > "$dir/password"
echo "$secret" > "$dir/totp"
echo "SSH test server is ready on 127.0.0.1:$port"
