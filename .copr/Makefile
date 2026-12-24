# COPR's "make srpm" build method starts here, as root in a throwaway Fedora.
root := $(abspath $(dir $(lastword $(MAKEFILE_LIST)))/..)

srpm:
	dnf -y install git-core cargo zstd curl rpm-build
	git config --global --add safe.directory $(root)
	$(root)/packaging/fedora/srpm.sh "$(outdir)"

.PHONY: srpm
