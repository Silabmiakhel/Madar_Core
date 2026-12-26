from config.bridge import invoke


def control(action, **values):
    return invoke('model-control', payload={'action': action, **values}, timeout=12)
