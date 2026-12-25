/// In-process registry of machine-addressable harness nodes (controls and status projections).
class HarnessNode {
  const HarnessNode({
    this.text,
    this.disabled,
    this.press,
    this.setText,
  });

  final String Function()? text;
  final bool Function()? disabled;
  final void Function()? press;
  final void Function(String value)? setText;
}

class SceneHarnessRegistry {
  final Map<String, HarnessNode> _nodes = <String, HarnessNode>{};
  Future<bool> Function()? _resetHandler;

  void registerNode(String id, HarnessNode node) {
    _nodes[id] = node;
  }

  void unregisterNode(String id) {
    _nodes.remove(id);
  }

  HarnessNode? getNode(String id) => _nodes[id];

  void setResetHandler(Future<bool> Function()? handler) {
    _resetHandler = handler;
  }

  Future<bool> resetSurface() async {
    final handler = _resetHandler;
    if (handler != null) {
      return await handler();
    }
    return true;
  }

  void clear() {
    _nodes.clear();
    _resetHandler = null;
  }
}
