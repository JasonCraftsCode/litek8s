.PHONY: help deps build release test test-one fmt lint check clean apiserver

CARGO := ./dev/cargo

help:
	@grep -E '^[a-zA-Z_-]+:.*?## .*$$' $(MAKEFILE_LIST) | awk 'BEGIN{FS=":.*?## "}{printf "  %-12s %s\n",$$1,$$2}'

deps: ## fetch deps
	$(CARGO) fetch

build: ## debug build
	$(CARGO) build

release: ## release build
	$(CARGO) build --release

test: ## unit and API tests (no Docker needed)
	$(CARGO) test

test-one: ## run one test: make test-one T=name
	$(CARGO) test $(T)

fmt: ## format
	cargo fmt

lint: ## clippy
	$(CARGO) clippy --all-targets -- -D warnings

check: fmt lint test ## fmt+lint+test

clean: ## wipe target
	cargo clean

apiserver: ## API server + controllers + a local node; kubeconfig in /tmp/litek8s.kubeconfig
	$(CARGO) run -- apiserver --kubeconfig /tmp/litek8s.kubeconfig
