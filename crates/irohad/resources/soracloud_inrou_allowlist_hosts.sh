if [ -f /etc/soracloud/allowlist-hosts ]; then
  cp /etc/hosts /tmp/soracloud-hosts
  while IFS= read -r line; do grep -qxF "$line" /tmp/soracloud-hosts || echo "$line" >> /tmp/soracloud-hosts; done < /etc/soracloud/allowlist-hosts
  cat /tmp/soracloud-hosts > /etc/hosts
  rm -f /tmp/soracloud-hosts
fi
