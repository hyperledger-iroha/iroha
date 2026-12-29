# Security policy

## Confidential reporting

For suspected security issues affecting Hyperledger Iroha, write privately to
[security@hyperledger.org](mailto:security@hyperledger.org). The upstream
[Hyperledger security policy](https://github.com/hyperledger-iroha/iroha/blob/118fced3f3407e4a51444a4d11ec478d7a7ff5b8/SECURITY.md)
also describes confidential reporting through the Hyperledger tracker using
the **Security issue** security level. Do not put sensitive details in public
issues, pull requests, or CI logs.

The community-maintained Iroha 1 fork offers no security response SLA,
commercial support or production guarantees. Rebuilt packages alone do not
establish that a particular network, backend or upgrade path is supported.

## CI trust boundary

Pull requests build on GitHub-hosted runners with a read-only token, without
registry credentials or publication steps. The Debian package and local image
can be tested without pushing them. Publishing runs separately on trusted
pushes or maintainer dispatches; GitHub releases require a release tag.
